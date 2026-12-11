//! Export samples into the card's library, `/LIBRARY/<folder>/`, for the on-device sample browser.
//!
//! A library file is a plain PCM WAV that Roland's stock import accepts: converted as a pad
//! import converts audio (up to 44.1 kHz, mono or stereo, 16-bit or 8-bit kept), with a standard
//! 44-byte header and no extra chunks. The device converts it when it loads it onto a pad.
//! Library files carry no pad settings, so the device gives them the stock import's defaults.
//! Exporting never touches the pads, `PAD_INFO.BIN` or anything under `ROLAND/`.
use crate::write::{convert, Header};
use crate::Card;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The library's folder at the card root.
pub const LIBRARY_DIR: &str = "LIBRARY";

/// Something to export: an audio file FFmpeg can read, or an assigned pad.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LibrarySource {
    File(PathBuf),
    Pad(char, u8),
}

/// One planned library file. Nothing is written while planning.
#[derive(Clone, Debug)]
pub struct LibraryExport {
    pub source: LibrarySource,
    /// The file name in the library folder, such as `Kick.WAV`.
    pub name: String,
    pub destination: PathBuf,
    /// A file with this name (in any letter case) is already in the folder.
    pub exists: bool,
    input: PathBuf,
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Refuse names FAT cannot store, names starting with a dot, and names Windows would change.
pub fn check_library_name(name: &str) -> io::Result<()> {
    if name.is_empty() {
        return Err(invalid("the name is empty".into()));
    }
    if name.starts_with('.') {
        return Err(invalid(format!("\"{name}\" must not start with a dot")));
    }
    if let Some(c) = name
        .chars()
        .find(|c| c.is_control() || "\"*/:<>?\\|".contains(*c))
    {
        return Err(invalid(format!(
            "\"{}\" contains {c:?}, which a FAT card does not allow",
            name.escape_debug()
        )));
    }
    if name.ends_with([' ', '.']) {
        return Err(invalid(format!(
            "\"{name}\" must not end with a space or a dot"
        )));
    }
    if name.encode_utf16().count() > 255 {
        return Err(invalid(format!("\"{name}\" is longer than 255 characters")));
    }
    Ok(())
}

/// Find `name` in `dir`, ignoring letter case as FAT does. A missing `dir` holds nothing.
fn find_entry(dir: &Path, name: &str) -> io::Result<Option<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|entry| entry.eq_ignore_ascii_case(name))
        {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

impl Card {
    fn library_dir(&self) -> io::Result<PathBuf> {
        Ok(find_entry(&self.root, LIBRARY_DIR)?.unwrap_or_else(|| self.root.join(LIBRARY_DIR)))
    }

    /// The folders already in the library, in ASCII order as the device lists them.
    pub fn library_folders(&self) -> io::Result<Vec<String>> {
        let library = self.library_dir()?;
        let entries = match fs::read_dir(&library) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut folders = Vec::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            if let Some(name) = entry.file_name().to_str() {
                if !name.starts_with('.') {
                    folders.push(name.to_owned());
                }
            }
        }
        folders.sort();
        Ok(folders)
    }

    /// Check the folder and file names and find files already in the folder, writing nothing.
    pub fn plan_library_export(
        &self,
        folder: &str,
        sources: &[LibrarySource],
    ) -> io::Result<Vec<LibraryExport>> {
        check_library_name(folder).map_err(|e| invalid(format!("invalid folder name: {e}")))?;
        if sources.is_empty() {
            return Err(invalid("nothing to export".into()));
        }
        let library = self.library_dir()?;
        let folder_dir = find_entry(&library, folder)?.unwrap_or_else(|| library.join(folder));
        let mut plan: Vec<LibraryExport> = Vec::new();
        for source in sources {
            let input = match source {
                LibrarySource::File(path) => path.clone(),
                LibrarySource::Pad(bank, number) => self
                    .pad(*bank, *number)
                    .ok_or_else(|| invalid(format!("invalid pad {bank}{number}")))?
                    .file
                    .clone()
                    .ok_or_else(|| invalid(format!("pad {bank}{number} is empty")))?,
            };
            let stem = input
                .file_stem()
                .and_then(|stem| stem.to_str())
                .ok_or_else(|| invalid(format!("{} has no usable file name", input.display())))?;
            let name = format!("{stem}.WAV");
            check_library_name(&name).map_err(|e| invalid(format!("invalid file name: {e}")))?;
            if let Some(other) = plan.iter().find(|p| p.name.eq_ignore_ascii_case(&name)) {
                return Err(invalid(format!(
                    "two exports would both be named {name} (from {} and {})",
                    other.input.display(),
                    input.display()
                )));
            }
            let existing = find_entry(&folder_dir, &name)?;
            if let Some(path) = &existing {
                if !fs::symlink_metadata(path)?.is_file() {
                    return Err(invalid(format!(
                        "{} is in the library but is not a file",
                        path.display()
                    )));
                }
            }
            plan.push(LibraryExport {
                source: source.clone(),
                destination: existing.clone().unwrap_or_else(|| folder_dir.join(&name)),
                exists: existing.is_some(),
                name,
                input,
            });
        }
        Ok(plan)
    }

    /// Convert each source to a plain WAV and write it to `/LIBRARY/<folder>/`, creating the
    /// folders when needed. Files already in the folder are replaced only when `overwrite` is
    /// true. Every source is converted before the first file is written, so a failed
    /// conversion writes nothing. Returns the written files.
    pub fn export_to_library(
        &self,
        folder: &str,
        sources: &[LibrarySource],
        overwrite: bool,
    ) -> io::Result<Vec<PathBuf>> {
        let plan = self.plan_library_export(folder, sources)?;
        let existing: Vec<&str> = plan
            .iter()
            .filter(|p| p.exists)
            .map(|p| p.name.as_str())
            .collect();
        if !overwrite && !existing.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "already in the library folder {folder}: {}",
                    existing.join(", ")
                ),
            ));
        }
        // Stage at the card root: the same file system as the library, outside any folder
        // the device lists.
        let staging = tempfile::Builder::new()
            .prefix(".sp404sx-export-")
            .tempdir_in(&self.root)?;
        let mut staged = Vec::with_capacity(plan.len());
        for (index, export) in plan.iter().enumerate() {
            let work = staging.path().join(index.to_string());
            fs::create_dir(&work)?;
            let (file, _, _) = convert(&export.input, &work, Header::Plain).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("could not convert {}: {e}", export.input.display()),
                )
            })?;
            staged.push(file);
        }
        if let Some(folder_dir) = plan.first().and_then(|p| p.destination.parent()) {
            fs::create_dir_all(folder_dir)?;
        }
        let mut written = Vec::with_capacity(plan.len());
        for (export, file) in plan.iter().zip(staged) {
            if let Err(e) = fs::rename(&file, &export.destination) {
                let done = written
                    .iter()
                    .filter_map(|p: &PathBuf| p.file_name())
                    .map(|n| n.to_string_lossy())
                    .collect::<Vec<_>>();
                return Err(io::Error::new(
                    e.kind(),
                    format!(
                        "could not write {}: {e}{}",
                        export.destination.display(),
                        if done.is_empty() {
                            String::new()
                        } else {
                            format!(" (already written: {})", done.join(", "))
                        }
                    ),
                ));
            }
            written.push(export.destination.clone());
        }
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write::tests::{card, wav};
    use std::collections::BTreeMap;

    /// Every file under `dir`, with its bytes.
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut pending = vec![dir.to_owned()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    files.insert(path.clone(), fs::read(&path).unwrap());
                }
            }
        }
        files
    }

    /// The plain WAV holding the same audio and format as a pad sample: the pad's 512-byte
    /// header becomes a 44-byte one, without the `RLND` chunk.
    fn plain_from_pad(pad: &[u8]) -> Vec<u8> {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(pad.len() as u32 - 512 + 36).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&pad[20..36]);
        wav.extend_from_slice(&pad[504..512]);
        wav.extend_from_slice(&pad[512..]);
        wav
    }

    /// Check the standard 44-byte layout: `RIFF`, a 16-byte PCM `fmt `, then `data`.
    fn assert_plain_wav(wav: &[u8]) {
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize,
            wav.len() - 8
        );
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1);
        assert_eq!(&wav[36..40], b"data");
        let length = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(wav.len(), 44 + length + length % 2);
        assert!(!wav.windows(4).any(|chunk| chunk == b"RLND"));
    }

    #[test]
    fn exported_file_is_a_plain_wav_with_a_pad_imports_audio() {
        let (root, mut card) = card();
        let source = root.path().join("Kick 01.wav");
        let pcm = wav(&source, 2);
        assert!(!root.path().join("LIBRARY").exists());

        let written = card
            .export_to_library("Drums", &[LibrarySource::File(source.clone())], false)
            .unwrap();
        let exported_path = root.path().join("LIBRARY/Drums/Kick 01.WAV");
        assert_eq!(written, vec![exported_path.clone()]);
        let exported = fs::read(&exported_path).unwrap();
        assert_plain_wav(&exported);
        assert_eq!(&exported[44..], pcm);

        card.import_sample('C', 4, &source).unwrap();
        let on_pad = fs::read(root.path().join("ROLAND/SP-404SX/SMPL/C0000004.WAV")).unwrap();
        assert_eq!(exported, plain_from_pad(&on_pad));
        // Only the library file was added: no sidecar, no leftover staging folder.
        assert_eq!(
            fs::read_dir(root.path().join("LIBRARY/Drums"))
                .unwrap()
                .count(),
            1
        );
        assert!(!fs::read_dir(root.path()).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with('.')));
    }

    #[test]
    fn exported_8_bit_odd_length_file_matches_a_pad_import() {
        let (root, mut card) = card();
        let source = root.path().join("eight.wav");
        let mut data = Vec::new();
        data.extend_from_slice(b"RIFF");
        data.extend_from_slice(&42u32.to_le_bytes());
        data.extend_from_slice(b"WAVEfmt ");
        data.extend_from_slice(&16u32.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&22050u32.to_le_bytes());
        data.extend_from_slice(&22050u32.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&8u16.to_le_bytes());
        data.extend_from_slice(b"data");
        data.extend_from_slice(&5u32.to_le_bytes());
        data.extend_from_slice(&[0, 64, 128, 192, 255, 0]);
        fs::write(&source, data).unwrap();

        card.export_to_library("Lofi", &[LibrarySource::File(source.clone())], false)
            .unwrap();
        card.import_sample('A', 2, &source).unwrap();
        let exported = fs::read(root.path().join("LIBRARY/Lofi/eight.WAV")).unwrap();
        let on_pad = fs::read(root.path().join("ROLAND/SP-404SX/SMPL/A0000002.WAV")).unwrap();
        assert_plain_wav(&exported);
        assert_eq!(
            u32::from_le_bytes(exported[24..28].try_into().unwrap()),
            22050
        );
        assert_eq!(u16::from_le_bytes(exported[34..36].try_into().unwrap()), 8);
        assert_eq!(&exported[44..], &[0, 64, 128, 192, 255, 0]);
        assert_eq!(exported, plain_from_pad(&on_pad));
    }

    #[test]
    fn exporting_pads_copies_their_audio_and_changes_nothing_under_roland() {
        let (root, mut card) = card();
        let source = root.path().join("source.wav");
        wav(&source, 1);
        card.import_sample('B', 3, &source).unwrap();
        wav(&source, 2);
        card.import_sample('J', 12, &source).unwrap();
        let before = snapshot(&root.path().join("ROLAND"));

        let written = card
            .export_to_library(
                "My pads",
                &[LibrarySource::Pad('b', 3), LibrarySource::Pad('J', 12)],
                false,
            )
            .unwrap();
        assert_eq!(written.len(), 2);
        assert_eq!(snapshot(&root.path().join("ROLAND")), before);
        let smpl = root.path().join("ROLAND/SP-404SX/SMPL");
        for name in ["B0000003.WAV", "J0000012.WAV"] {
            let exported = fs::read(root.path().join("LIBRARY/My pads").join(name)).unwrap();
            assert_plain_wav(&exported);
            assert_eq!(
                exported,
                plain_from_pad(&fs::read(smpl.join(name)).unwrap())
            );
        }
        // Reopening shows the same pads: PAD_INFO.BIN and the samples are untouched.
        let reopened = Card::open(root.path()).unwrap();
        assert_eq!(reopened.info, card.info);
    }

    #[test]
    fn refuses_bad_names_and_empty_pads_without_writing() {
        let (root, card) = card();
        let source = root.path().join("ok.wav");
        wav(&source, 1);
        let file = [LibrarySource::File(source.clone())];
        for folder in [
            "",
            ".hidden",
            "a/b",
            "a\\b",
            "a:b",
            "what?",
            "star*",
            "<x>",
            "pipe|",
            "quote\"",
            "tab\there",
            "trailing.",
            "trailing ",
            &"x".repeat(256),
        ] {
            let error = card.export_to_library(folder, &file, false).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{folder:?}");
        }
        for name in ["what?.wav", ".hidden.wav", "a:b.mp3"] {
            let path = root.path().join(name);
            fs::copy(&source, &path).unwrap();
            let error = card
                .export_to_library("Ok", &[LibrarySource::File(path)], false)
                .unwrap_err();
            assert!(error.to_string().contains("invalid file name"), "{error}");
        }
        let error = card
            .export_to_library("Ok", &[LibrarySource::Pad('A', 1)], false)
            .unwrap_err();
        assert!(error.to_string().contains("empty"));
        assert!(card
            .export_to_library("Ok", &[LibrarySource::Pad('K', 1)], false)
            .is_err());
        // Two sources that would get the same name.
        let other = root.path().join("OK.flac");
        fs::copy(&source, &other).unwrap();
        let error = card
            .export_to_library("Ok", &[file[0].clone(), LibrarySource::File(other)], false)
            .unwrap_err();
        assert!(error.to_string().contains("both be named"));
        // A conversion failure writes nothing, not even the folders.
        let broken = root.path().join("broken.wav");
        fs::write(&broken, b"not audio").unwrap();
        assert!(card
            .export_to_library("Ok", &[file[0].clone(), LibrarySource::File(broken)], false)
            .is_err());
        assert!(!root.path().join("LIBRARY").exists());
        // Long names and non-letter characters FAT allows are fine.
        let long = root
            .path()
            .join(format!("{} (take 2) [v1] & more", "Long name".repeat(10)));
        fs::copy(&source, &long).unwrap();
        card.export_to_library("Ok", &[LibrarySource::File(long)], false)
            .unwrap();
    }

    #[test]
    fn replaces_existing_files_only_when_asked_and_reuses_folders_in_any_case() {
        let (root, card) = card();
        let source = root.path().join("snare.wav");
        wav(&source, 1);
        let existing = root.path().join("library/DRUMS");
        fs::create_dir_all(&existing).unwrap();
        fs::write(existing.join("SNARE.wav"), b"older file").unwrap();
        assert_eq!(card.library_folders().unwrap(), vec!["DRUMS"]);

        let plan = card
            .plan_library_export("Drums", &[LibrarySource::File(source.clone())])
            .unwrap();
        assert!(plan[0].exists);
        assert_eq!(plan[0].destination, existing.join("SNARE.wav"));
        let error = card
            .export_to_library("Drums", &[LibrarySource::File(source.clone())], false)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(existing.join("SNARE.wav")).unwrap(), b"older file");

        card.export_to_library("Drums", &[LibrarySource::File(source)], true)
            .unwrap();
        let replaced = fs::read(existing.join("SNARE.wav")).unwrap();
        assert_plain_wav(&replaced);
        assert_eq!(fs::read_dir(&existing).unwrap().count(), 1);
        assert_eq!(
            fs::read_dir(root.path().join("library")).unwrap().count(),
            1
        );
        // No second library folder next to the existing one.
        assert!(!fs::read_dir(root.path())
            .unwrap()
            .any(|e| e.unwrap().file_name() == "LIBRARY"));
    }

    #[test]
    fn lists_library_folders_in_ascii_order() {
        let (root, card) = card();
        assert!(card.library_folders().unwrap().is_empty());
        for folder in ["c", "B", "a", ".hidden"] {
            fs::create_dir_all(root.path().join("LIBRARY").join(folder)).unwrap();
        }
        fs::write(root.path().join("LIBRARY/file.WAV"), b"").unwrap();
        assert_eq!(card.library_folders().unwrap(), vec!["B", "a", "c"]);
    }
}

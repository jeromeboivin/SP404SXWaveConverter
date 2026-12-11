use sp404sx_wave_converter::{Card, LibrarySource};
use std::env;
use std::process::{Command, ExitCode};

#[cfg(feature = "gui")]
mod gui;
#[cfg(feature = "gui")]
mod gui_editor;
#[cfg(feature = "gui")]
mod player;

fn print_usage() {
    println!(
        "SP-404SX/A card sample manager\n\
         Usage:\n  \
         sp404sx-wave-converter gui [CARD_ROOT]\n  \
         sp404sx-wave-converter list CARD_ROOT [BANK]\n  \
         sp404sx-wave-converter play CARD_ROOT BANK PAD\n  \
         sp404sx-wave-converter export CARD_ROOT FOLDER [--overwrite] (FILE | --pad PAD)...\n\n\
         The list and play commands are read-only. CLI playback requires ffplay and \
         previews the entire sample without pad trim settings.\n\n\
         export converts audio files (any format FFmpeg reads) or assigned pads (such as A1) \
         to pad-format WAV files in LIBRARY/FOLDER on the card, for the on-device sample \
         browser. It never changes the pads. Existing library files are only replaced \
         with --overwrite."
    );
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("gui") => {
            if args.len() > 2 {
                return Err("gui accepts at most one card root".into());
            }
            #[cfg(feature = "gui")]
            return gui::run(args.get(1).cloned());
            #[cfg(not(feature = "gui"))]
            return Err("this build does not include the GUI".into());
        }
        Some("list") => {
            if !(2..=3).contains(&args.len()) {
                return Err("list requires a card root and optionally a bank".into());
            }
            let bank = args.get(2).map(|value| parse_bank(value)).transpose()?;
            let card = Card::open(&args[1]).map_err(|error| error.to_string())?;
            for pad in card
                .pads()
                .iter()
                .filter(|pad| bank.is_none_or(|b| b == pad.bank))
            {
                match pad.file_size {
                    Some(size) => println!(
                        "{}{:02}  {size} bytes  {} channel(s)",
                        pad.bank, pad.number, pad.channels
                    ),
                    None => println!("{}{:02}  empty", pad.bank, pad.number),
                }
            }
        }
        Some("play") => {
            if args.len() != 4 {
                return Err("play requires a card root, bank and pad number".into());
            }
            let bank = parse_bank(&args[2])?;
            let number: u8 = args[3]
                .parse()
                .map_err(|_| "pad must be a number from 1 to 12")?;
            let card = Card::open(&args[1]).map_err(|error| error.to_string())?;
            let pad = card
                .pad(bank, number)
                .ok_or("pad must be a number from 1 to 12")?;
            let file = pad.file.as_ref().ok_or("pad is empty")?;
            let status = Command::new("ffplay")
                .args(["-nodisp", "-autoexit", "-loglevel", "error"])
                .arg(file)
                .status()
                .map_err(|error| format!("could not start ffplay: {error}"))?;
            if !status.success() {
                return Err(format!("ffplay failed: {status}"));
            }
        }
        Some("export") => {
            if args.len() < 3 {
                return Err("export requires a card root, a folder name and files or pads".into());
            }
            let mut overwrite = false;
            let mut sources = Vec::new();
            let mut rest = args[3..].iter();
            while let Some(arg) = rest.next() {
                match arg.as_str() {
                    "--overwrite" => overwrite = true,
                    "--pad" => {
                        let pad = rest.next().ok_or("--pad requires a pad such as A1")?;
                        let (bank, number) = parse_pad(pad)?;
                        sources.push(LibrarySource::Pad(bank, number));
                    }
                    _ => sources.push(LibrarySource::File(arg.into())),
                }
            }
            if sources.is_empty() {
                return Err("export requires at least one file or --pad".into());
            }
            let card = Card::open(&args[1]).map_err(|error| error.to_string())?;
            let written = card
                .export_to_library(&args[2], &sources, overwrite)
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        format!("{error}; add --overwrite to replace them")
                    } else {
                        error.to_string()
                    }
                })?;
            for path in written {
                println!("{}", path.display());
            }
        }
        Some("--help" | "-h" | "help") => print_usage(),
        Some(command) => return Err(format!("unknown command: {command}")),
    }
    Ok(())
}

fn parse_bank(value: &str) -> Result<char, String> {
    let mut chars = value.chars();
    let bank = chars
        .next()
        .ok_or("bank must be A through J")?
        .to_ascii_uppercase();
    if chars.next().is_some() || !('A'..='J').contains(&bank) {
        return Err("bank must be A through J".into());
    }
    Ok(bank)
}

/// Parse a pad such as `A1` or `j12`.
fn parse_pad(value: &str) -> Result<(char, u8), String> {
    let split = value
        .char_indices()
        .nth(1)
        .map_or(value.len(), |(index, _)| index);
    let bank = parse_bank(&value[..split])?;
    let number = value[split..]
        .parse::<u8>()
        .ok()
        .filter(|number| (1..=12).contains(number))
        .ok_or_else(|| format!("{value} is not a pad: use a bank and a number, such as A1"))?;
    Ok((bank, number))
}

fn main() -> ExitCode {
    if let Err(error) = run() {
        eprintln!("Error: {error}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

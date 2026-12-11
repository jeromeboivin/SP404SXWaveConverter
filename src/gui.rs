use crate::gui_editor::{Action as EditorAction, EditorView};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use sp404sx_wave_converter::{Card, LibrarySource, PadTransfer};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub fn run(initial_root: Option<String>) -> Result<(), String> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png"))
        .map_err(|error| format!("could not decode application icon: {error}"))?;
    let skin = skin_image()?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("sp404sx-wave-converter")
            .with_icon(icon)
            .with_inner_size([310.0, 370.0])
            .with_min_inner_size([310.0, 370.0]),
        ..Default::default()
    };
    eframe::run_native(
        "SP-404SX Wave Converter",
        options,
        Box::new(|cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.extreme_bg_color = Color32::TRANSPARENT;
            for widget in [
                &mut visuals.widgets.noninteractive,
                &mut visuals.widgets.inactive,
                &mut visuals.widgets.hovered,
                &mut visuals.widgets.active,
                &mut visuals.widgets.open,
            ] {
                widget.bg_fill = Color32::TRANSPARENT;
                widget.weak_bg_fill = Color32::TRANSPARENT;
            }
            cc.egui_ctx.set_visuals(visuals);
            cc.egui_ctx.style_mut(|style| {
                style
                    .text_styles
                    .insert(egui::TextStyle::Body, FontId::proportional(12.0));
                style
                    .text_styles
                    .insert(egui::TextStyle::Button, FontId::proportional(12.0));
            });
            let skin = cc
                .egui_ctx
                .load_texture("background skin", skin, skin_texture_options());
            Ok(Box::new(App::new(initial_root, skin, settings_path())))
        }),
    )
    .map_err(|error| format!("could not start GUI: {error}"))
}

fn skin_image() -> Result<egui::ColorImage, String> {
    let image = eframe::icon_data::from_png_bytes(include_bytes!("../bg.png"))
        .map_err(|error| format!("could not decode background skin: {error}"))?;
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [image.width as usize, image.height as usize],
        &image.rgba,
    ))
}

fn skin_texture_options() -> egui::TextureOptions {
    egui::TextureOptions {
        mipmap_mode: Some(egui::TextureFilter::Linear),
        ..egui::TextureOptions::LINEAR
    }
}

fn skin_rect(window: Rect, image_size: Vec2) -> Rect {
    let scale = (window.width() / image_size.x).min(window.height() / image_size.y);
    let size = image_size * scale;
    Rect::from_min_size(
        Pos2::new(window.center().x - size.x / 2.0, window.top()),
        size,
    )
}

fn skin_fill_rect(window: Rect, image_size: Vec2) -> Rect {
    let scale = (window.width() / image_size.x).max(window.height() / image_size.y);
    Rect::from_center_size(window.center(), image_size * scale)
}

fn header_bottom(skin: Rect) -> f32 {
    skin.top() + skin.height() * (250.0 / 1367.0)
}

fn settings_path() -> Result<PathBuf, String> {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".config"))
        })
        .ok_or("No absolute XDG_CONFIG_HOME or HOME directory is available")?;
    Ok(config_dir
        .join("sp404sx-wave-converter")
        .join("last-card-folder"))
}

fn read_last_card(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(root) if root.is_empty() => Err("The remembered card folder is empty".into()),
        Ok(root) => Ok(Some(root)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Could not read remembered card folder: {error}")),
    }
}

fn save_last_card(path: &Path, root: &str) -> Result<(), String> {
    let root = std::path::absolute(root)
        .map_err(|error| format!("Could not resolve card folder: {error}"))?;
    let root = root
        .to_str()
        .ok_or("The absolute card folder path is not valid UTF-8")?;
    let dir = path.parent().ok_or("Invalid settings path")?;
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("Could not create settings directory: {error}"))?;
    let mut file = tempfile::NamedTempFile::new_in(dir)
        .map_err(|error| format!("Could not create settings file: {error}"))?;
    file.write_all(root.as_bytes())
        .map_err(|error| format!("Could not write settings file: {error}"))?;
    file.persist(path)
        .map_err(|error| format!("Could not save settings file: {}", error.error))?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PadMode {
    Copy,
    Exchange,
}

/// Hardware-style two-pad operation: pick the source, pick the destination, then confirm.
#[derive(Clone, Copy)]
struct PendingTransfer {
    mode: PadMode,
    source: Option<(char, u8)>,
    destination: Option<(char, u8)>,
}

/// Export to the card's library: name a folder, press pads in any bank then REC, or pick files.
struct PendingExport {
    folder: String,
    pads: Vec<(char, u8)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PadMark {
    None,
    Candidate(bool),
    Source,
    Destination,
    Chosen,
}

struct App {
    root: String,
    card: Option<Card>,
    bank: char,
    selected: Option<u8>,
    transfer: Option<PendingTransfer>,
    export: Option<PendingExport>,
    player: Option<Child>,
    playing: Option<(char, u8)>,
    message: String,
    skin: egui::TextureHandle,
    settings_path: Result<PathBuf, String>,
    editor: Option<EditorView>,
}

impl App {
    fn new(
        initial_root: Option<String>,
        skin: egui::TextureHandle,
        settings_path: Result<PathBuf, String>,
    ) -> Self {
        let explicit_root = initial_root.is_some();
        let (root, message) = if let Some(root) = initial_root {
            (root, String::new())
        } else {
            match settings_path.as_ref() {
                Ok(path) => match read_last_card(path) {
                    Ok(root) => (root.unwrap_or_default(), String::new()),
                    Err(error) => (String::new(), error),
                },
                Err(error) => (String::new(), error.clone()),
            }
        };
        let mut app = Self {
            root,
            card: None,
            bank: 'A',
            selected: None,
            transfer: None,
            export: None,
            player: None,
            playing: None,
            message,
            skin,
            settings_path,
            editor: None,
        };
        if !app.root.is_empty() {
            app.open_card(explicit_root);
        }
        app
    }

    fn open_card(&mut self, remember: bool) {
        self.selected = None;
        self.transfer = None;
        self.export = None;
        match Card::open(&self.root) {
            Ok(card) => {
                self.card = Some(card);
                self.message = "Card opened.".into();
                if remember {
                    let result = match &self.settings_path {
                        Ok(path) => save_last_card(path, &self.root),
                        Err(error) => Err(error.clone()),
                    };
                    if let Err(error) = result {
                        self.message
                            .push_str(&format!(" Could not remember card folder: {error}"));
                    }
                }
            }
            Err(error) => {
                self.card = None;
                self.message = error.to_string();
            }
        }
    }

    fn open_selected_card(&mut self, path: &Path) {
        let Some(path) = path.to_str() else {
            self.message = "The selected folder path is not valid UTF-8.".into();
            return;
        };
        self.root = path.to_owned();
        self.stop();
        self.open_card(true);
    }

    fn browse_card(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title("Select SP-404SX card folder");
        if Path::new(&self.root).is_dir() {
            dialog = dialog.set_directory(&self.root);
        }
        if let Some(path) = dialog.pick_folder() {
            self.open_selected_card(&path);
        }
    }

    fn stop(&mut self) -> bool {
        if let Some(mut player) = self.player.take() {
            match player.try_wait() {
                Ok(Some(status)) if !status.success() => {
                    self.message = format!("Playback failed: {status}");
                }
                Ok(Some(_)) => {}
                Ok(None) => {
                    if let Err(error) = player.kill().and_then(|_| player.wait().map(|_| ())) {
                        self.message = format!("Could not stop playback: {error}");
                        self.player = Some(player);
                        return false;
                    }
                }
                Err(error) => {
                    self.message = format!("Could not check playback: {error}");
                    self.player = Some(player);
                    return false;
                }
            }
        }
        self.playing = None;
        true
    }

    fn play(&mut self, number: u8) {
        if !self.stop() {
            return;
        }
        let Some(pad) = self
            .card
            .as_ref()
            .and_then(|card| card.pad(self.bank, number))
        else {
            return;
        };
        let Some(file) = pad.file.as_ref() else {
            return;
        };
        let (start, duration) = match pad.preview_range() {
            Ok(range) => range,
            Err(error) => {
                self.message = format!("Cannot preview sample: {error}");
                return;
            }
        };
        let start = format!("{start:.9}");
        let duration = format!("{duration:.9}");
        match Command::new("ffplay")
            .args([
                "-nodisp",
                "-autoexit",
                "-loglevel",
                "error",
                "-ss",
                &start,
                "-t",
                &duration,
            ])
            .arg(file)
            .stdout(Stdio::null())
            .spawn()
        {
            Ok(child) => {
                self.player = Some(child);
                self.playing = Some((self.bank, number));
                self.message = format!("Previewing {}{number}.", self.bank);
            }
            Err(error) => self.message = format!("Could not start ffplay: {error}"),
        }
    }

    fn confirm(title: &str, description: &str) -> bool {
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(description)
            .set_buttons(rfd::MessageButtons::YesNo)
            .set_level(rfd::MessageLevel::Warning)
            .show()
            == rfd::MessageDialogResult::Yes
    }

    fn import(&mut self, number: u8) {
        let Some(card) = self.card.as_ref() else {
            self.message = "Open a formatted card first.".into();
            return;
        };
        let assigned = card
            .pad(self.bank, number)
            .is_some_and(|pad| pad.file.is_some());
        let Some(path) = rfd::FileDialog::new()
            .set_title("Select an audio sample")
            .pick_file()
        else {
            return;
        };
        if assigned
            && !Self::confirm(
                "Replace sample?",
                &format!("Replace the sample on {}{number}?", self.bank),
            )
        {
            return;
        }
        if !self.stop() {
            return;
        }
        let Some(card) = self.card.as_mut() else {
            return;
        };
        self.message = match card.import_sample(self.bank, number, &path) {
            Ok(()) => format!("Imported sample to {}{number}.", self.bank),
            Err(error) => format!("Import failed: {error}"),
        };
        self.refresh_after_change();
    }

    /// Import separated stems into the first free pads, starting at the editor's bank.
    fn copy_stems_to_free_pads(
        &mut self,
        editor: &EditorView,
        files: Vec<(String, tempfile::NamedTempFile)>,
    ) -> String {
        if !self.stop() {
            return "Could not stop the preview first.".into();
        }
        let Some(card) = self.card.as_mut() else {
            return "Card is not open.".into();
        };
        if card.root != editor.root {
            return "Card changed since the editor was opened.".into();
        }
        let free = free_pads(card, editor.pad.bank, files.len());
        if free.len() < files.len() {
            return format!(
                "Need {} free pads but only {} are free; nothing was copied.",
                files.len(),
                free.len()
            );
        }
        let mut done = Vec::new();
        for ((name, file), (bank, number)) in files.iter().zip(&free) {
            if let Err(error) = card.import_sample(*bank, *number, file.path()) {
                let message = format!(
                    "Copy of {name} to {bank}{number} failed: {error}{}",
                    if done.is_empty() {
                        String::new()
                    } else {
                        format!(" (already copied: {})", done.join(", "))
                    }
                );
                self.refresh_after_change();
                return message;
            }
            done.push(format!("{name} -> {bank}{number}"));
        }
        self.refresh_after_change();
        let message = format!("Copied to free pads: {}.", done.join(", "));
        self.message = message.clone();
        message
    }

    fn delete(&mut self, number: u8) {
        if !Self::confirm(
            "Delete sample?",
            &format!("Permanently delete the sample on {}{number}?", self.bank),
        ) {
            return;
        }
        if !self.stop() {
            return;
        }
        let Some(card) = self.card.as_mut() else {
            self.message = "Open a formatted card first.".into();
            return;
        };
        self.message = match card.delete_sample(self.bank, number) {
            Ok(()) => format!("Deleted sample from {}{number}.", self.bank),
            Err(error) => format!("Delete failed: {error}"),
        };
        self.refresh_after_change();
    }

    /// How many samples are in `bank`, or on the whole card when `bank` is `None`.
    fn sample_count(&self, bank: Option<char>) -> usize {
        self.card.as_ref().map_or(0, |card| {
            card.pads()
                .iter()
                .filter(|pad| bank.is_none_or(|bank| bank == pad.bank) && pad.file.is_some())
                .count()
        })
    }

    /// Delete every sample in `bank`, or on every pad when `bank` is `None`, after confirming.
    fn clear_pads(&mut self, bank: Option<char>, confirm: impl FnOnce(&str, &str) -> bool) {
        let count = self.sample_count(bank);
        let place = bank.map_or("on the card".to_string(), |bank| format!("in bank {bank}"));
        if !confirm(
            "Clear pads?",
            &format!(
                "Permanently delete all {count} sample(s) {place}? Their pad settings are \
                 reset. This cannot be undone."
            ),
        ) {
            return;
        }
        if !self.stop() {
            return;
        }
        let Some(card) = self.card.as_mut() else {
            self.message = "Open a formatted card first.".into();
            return;
        };
        self.message = match card.clear_pads(bank) {
            Ok(deleted) => format!("Deleted {deleted} sample(s) {place}."),
            Err(error) => format!("Clear failed: {error}"),
        };
        self.selected = None;
        self.refresh_after_change();
    }

    fn pad_has_sample(&self, bank: char, number: u8) -> bool {
        self.card
            .as_ref()
            .and_then(|card| card.pad(bank, number))
            .is_some_and(|pad| pad.file.is_some())
    }

    fn start_transfer(&mut self, mode: PadMode) {
        if !self.stop() {
            return;
        }
        self.selected = None;
        self.transfer = Some(PendingTransfer {
            mode,
            source: None,
            destination: None,
        });
        self.message = match mode {
            PadMode::Copy => "CPY: press the pad holding the sample to copy.".into(),
            PadMode::Exchange => "CHG: press the first pad to exchange.".into(),
        };
    }

    fn cancel_transfer(&mut self) {
        if self.transfer.take().is_some() {
            self.message = "Cancelled.".into();
        }
    }

    /// A pad was pressed while a copy/exchange is in progress.
    fn pick_pad(&mut self, number: u8) {
        let Some(mut transfer) = self.transfer else {
            return;
        };
        let pad = (self.bank, number);
        let has_sample = self.pad_has_sample(pad.0, pad.1);
        let verb = match transfer.mode {
            PadMode::Copy => "copy",
            PadMode::Exchange => "exchange",
        };
        self.message = match transfer.source {
            None if has_sample => {
                transfer.source = Some(pad);
                "Now press the destination pad (you can switch bank).".into()
            }
            None => "That pad is empty; press a pad that holds a sample.".into(),
            Some(source) if source == pad => {
                transfer.source = None;
                transfer.destination = None;
                "Source cleared; press the pad holding the sample.".into()
            }
            Some(_) if transfer.mode == PadMode::Copy && has_sample => {
                transfer.destination = None;
                "Copy needs an empty destination pad; use Exchange to swap two samples.".into()
            }
            Some(source) => {
                transfer.destination = Some(pad);
                format!(
                    "Press REC to {verb} {}{} to {}{}.",
                    source.0, source.1, pad.0, pad.1
                )
            }
        };
        self.transfer = Some(transfer);
    }

    /// REC pressed: run the confirmed operation.
    fn finish_transfer(&mut self) {
        let Some(PendingTransfer {
            mode,
            source: Some(source),
            destination: Some(destination),
        }) = self.transfer
        else {
            return;
        };
        if !self.stop() {
            return;
        }
        self.transfer = None;
        let Some(card) = self.card.as_mut() else {
            self.message = "Open a formatted card first.".into();
            return;
        };
        let destination_occupied = card
            .pad(destination.0, destination.1)
            .is_some_and(|pad| pad.file.is_some());
        let (operation, label) = match mode {
            PadMode::Copy => (PadTransfer::Copy, "Copy"),
            PadMode::Exchange if destination_occupied => (PadTransfer::Swap, "Exchange"),
            PadMode::Exchange => (PadTransfer::Move, "Exchange"),
        };
        self.message = match card.transfer_sample(source, destination, operation) {
            Ok(()) => format!(
                "{label} completed: {}{} to {}{}.",
                source.0, source.1, destination.0, destination.1
            ),
            Err(error) => format!("{label} failed: {error}"),
        };
        self.refresh_after_change();
    }

    fn start_export(&mut self) {
        if !self.stop() {
            return;
        }
        let pads = self
            .selected
            .filter(|number| self.pad_has_sample(self.bank, *number))
            .map(|number| vec![(self.bank, number)])
            .unwrap_or_default();
        self.selected = None;
        self.export = Some(PendingExport {
            folder: String::new(),
            pads,
        });
        self.message = "LIB: name a library folder, then press pads and REC, \
                        or pick audio files with Files."
            .into();
    }

    fn cancel_export(&mut self) {
        if self.export.take().is_some() {
            self.message = "Cancelled.".into();
        }
    }

    /// A pad was pressed while choosing pads to export: add or remove it.
    fn toggle_export_pad(&mut self, number: u8) {
        let pad = (self.bank, number);
        let has_sample = self.pad_has_sample(pad.0, pad.1);
        let Some(export) = self.export.as_mut() else {
            return;
        };
        if !has_sample {
            self.message = "That pad is empty; press a pad that holds a sample.".into();
            return;
        }
        if let Some(index) = export.pads.iter().position(|chosen| *chosen == pad) {
            export.pads.remove(index);
        } else {
            export.pads.push(pad);
        }
        self.message = if export.pads.is_empty() {
            "No pads chosen; press the pads to export.".into()
        } else {
            let names: Vec<String> = export
                .pads
                .iter()
                .map(|(bank, number)| format!("{bank}{number}"))
                .collect();
            format!("Chosen: {}. Press REC to export.", names.join(", "))
        };
    }

    /// Write `sources` to the library folder being chosen, asking before replacing files.
    fn export_sources(
        &mut self,
        sources: Vec<LibrarySource>,
        confirm: impl FnOnce(&str, &str) -> bool,
    ) {
        let Some(folder) = self.export.as_ref().map(|export| export.folder.clone()) else {
            return;
        };
        let Some(card) = self.card.as_ref() else {
            self.message = "Open a formatted card first.".into();
            return;
        };
        let plan = match card.plan_library_export(&folder, &sources) {
            Ok(plan) => plan,
            Err(error) => {
                self.message = format!("Export failed: {error}");
                return;
            }
        };
        let existing: Vec<&str> = plan
            .iter()
            .filter(|export| export.exists)
            .map(|export| export.name.as_str())
            .collect();
        let overwrite = !existing.is_empty();
        if overwrite
            && !confirm(
                "Replace library files?",
                &format!(
                    "Replace these files in LIBRARY/{folder}?\n{}",
                    existing.join("\n")
                ),
            )
        {
            self.message = "Nothing exported.".into();
            return;
        }
        self.message = match card.export_to_library(&folder, &sources, overwrite) {
            Ok(written) => {
                self.export = None;
                format!("Exported {} file(s) to LIBRARY/{folder}.", written.len())
            }
            Err(error) => format!("Export failed: {error}"),
        };
    }

    /// The folder field, existing folders, Files, REC and Cancel shown while exporting.
    fn export_controls(&mut self, ui: &mut egui::Ui) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
        let (Some(export), card) = (self.export.as_mut(), self.card.as_ref()) else {
            return;
        };
        ui.label(
            egui::RichText::new("LIB")
                .monospace()
                .strong()
                .color(Color32::from_rgb(70, 220, 120)),
        );
        ui.add(
            egui::TextEdit::singleline(&mut export.folder)
                .desired_width(80.0)
                .hint_text("Folder"),
        )
        .on_hover_text("Library folder: LIBRARY/<folder> on the card");
        egui::ComboBox::from_id_salt("library folder")
            .selected_text("")
            .width(16.0)
            .show_ui(ui, |ui| match card.map(Card::library_folders) {
                Some(Ok(folders)) if !folders.is_empty() => {
                    for folder in folders {
                        if ui
                            .selectable_label(export.folder == folder, &folder)
                            .clicked()
                        {
                            export.folder = folder;
                        }
                    }
                }
                Some(Err(error)) => {
                    ui.label(format!("Could not list folders: {error}"));
                }
                _ => {
                    ui.label("No library folders yet.");
                }
            })
            .response
            .on_hover_text("Existing library folders");
        let named = !export.folder.is_empty();
        let ready = named && !export.pads.is_empty();
        let pads = export.pads.clone();
        let files = ui
            .add_enabled(named, egui::Button::new("Files"))
            .on_hover_text("Pick audio files to export to the library folder")
            .clicked();
        let rec = rec_button(ui, ready);
        let cancel = ui.button("Cancel").clicked();
        if files {
            if let Some(paths) = rfd::FileDialog::new()
                .set_title("Select audio files for the library")
                .pick_files()
            {
                let sources = paths.into_iter().map(LibrarySource::File).collect();
                self.export_sources(sources, Self::confirm);
            }
        } else if rec {
            let sources = pads
                .into_iter()
                .map(|(bank, number)| LibrarySource::Pad(bank, number))
                .collect();
            self.export_sources(sources, Self::confirm);
        } else if cancel {
            self.cancel_export();
        }
    }

    fn refresh_after_change(&mut self) {
        match Card::open(&self.root) {
            Ok(card) => self.card = Some(card),
            Err(error) => {
                self.card = None;
                self.message
                    .push_str(&format!(" Card refresh failed: {error}"));
            }
        }
    }

    fn edit(&mut self, number: u8) {
        if !self.stop() {
            return;
        }
        let Some(card) = self.card.as_ref() else {
            return;
        };
        let Some(pad) = card.pad(self.bank, number).cloned() else {
            return;
        };
        match EditorView::open(card.root.clone(), pad) {
            Ok(editor) => self.editor = Some(editor),
            Err(error) => self.message = format!("Could not open editor: {error}"),
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The blinking REC button that confirms a pad operation.
fn rec_button(ui: &mut egui::Ui, ready: bool) -> bool {
    let lit = ((ui.input(|input| input.time) * 2.0) as u64).is_multiple_of(2);
    let fill = if !ready {
        Color32::from_gray(60)
    } else if lit {
        Color32::from_rgb(235, 40, 30)
    } else {
        Color32::from_rgb(120, 25, 20)
    };
    ui.add_enabled(
        ready,
        egui::Button::new(egui::RichText::new("REC").strong().color(Color32::WHITE)).fill(fill),
    )
    .clicked()
}

fn paint_pad(ui: &egui::Ui, rect: Rect, number: u8, assigned: bool, selected: bool, mark: PadMark) {
    let painter = ui.painter();
    if assigned {
        painter.rect_filled(rect, 1.0, Color32::from_rgba_unmultiplied(230, 30, 15, 120));
    }
    painter.rect_stroke(
        rect,
        1.0,
        Stroke::new(1.0, Color32::WHITE),
        StrokeKind::Inside,
    );
    if selected {
        painter.rect_stroke(
            rect.expand(1.0),
            1.0,
            Stroke::new(2.0, Color32::from_rgb(25, 170, 45)),
            StrokeKind::Outside,
        );
    }
    let tag = match mark {
        PadMark::Candidate(true) => Some((Color32::from_rgb(255, 215, 40), None)),
        PadMark::Source => Some((Color32::from_rgb(255, 150, 30), Some("FROM"))),
        PadMark::Destination => Some((Color32::from_rgb(70, 170, 255), Some("TO"))),
        PadMark::Chosen => Some((Color32::from_rgb(70, 220, 120), Some("LIB"))),
        _ => None,
    };
    if let Some((color, label)) = tag {
        painter.rect_stroke(
            rect.expand(1.0),
            1.0,
            Stroke::new(2.5, color),
            StrokeKind::Outside,
        );
        if let Some(label) = label {
            painter.text(
                rect.left_bottom() + Vec2::new(3.0, -2.0),
                Align2::LEFT_BOTTOM,
                label,
                FontId::monospace(8.0),
                color,
            );
        }
    }
    let position = rect.center() + Vec2::new(0.0, -0.5);
    let font = FontId::monospace(19.0);
    for offset in [Vec2::ZERO, Vec2::new(0.6, 0.0), Vec2::new(0.0, 0.5)] {
        painter.text(
            position + offset,
            Align2::CENTER_CENTER,
            number.to_string(),
            font.clone(),
            Color32::WHITE,
        );
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let editor_viewport = egui::ViewportId::from_hash_of("sample_editor");
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.cancel_transfer();
            self.cancel_export();
        }
        if self.editor.is_some() && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd_to(editor_viewport, egui::ViewportCommand::Focus);
        } else if self.editor.is_some() && ctx.input(|input| input.pointer.any_pressed()) {
            ctx.send_viewport_cmd_to(editor_viewport, egui::ViewportCommand::Focus);
        }
        if let Some(player) = self.player.as_mut() {
            match player.try_wait() {
                Ok(Some(status)) => {
                    self.player = None;
                    self.playing = None;
                    if !status.success() {
                        self.message = format!("Playback failed: {status}");
                    }
                }
                Ok(None) => ctx.request_repaint_after(std::time::Duration::from_millis(250)),
                Err(error) => self.message = format!("Could not check playback: {error}"),
            }
        }
        let window = ctx.input(|input| input.screen_rect());
        let skin = skin_rect(window, self.skin.size_vec2());
        ctx.layer_painter(egui::LayerId::background())
            .with_clip_rect(window)
            .image(
                self.skin.id(),
                skin_fill_rect(window, self.skin.size_vec2()),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        ctx.layer_painter(egui::LayerId::background())
            .with_clip_rect(window)
            .image(
                self.skin.id(),
                skin,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        ctx.layer_painter(egui::LayerId::background()).rect_filled(
            Rect::from_min_max(Pos2::new(window.left(), header_bottom(skin)), window.max),
            0.0,
            Color32::from_black_alpha(150),
        );
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(11, 10)))
            .show(ctx, |ui| {
                if self.editor.is_some() {
                    ui.disable();
                }
                ui.add_space((header_bottom(skin) - ui.min_rect().top()).max(0.0) + 6.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label("SP-404SX Card Drive:");
                                ui.horizontal(|ui| {
                                    let input = ui.add(
                                        egui::TextEdit::singleline(&mut self.root)
                                            .desired_width(102.0)
                                            .hint_text("Card root"),
                                    );
                                    if ui
                                        .small_button("...")
                                        .on_hover_text("Browse for the card folder")
                                        .clicked()
                                    {
                                        self.browse_card();
                                    }
                                    let open = ui
                                        .small_button("↻")
                                        .on_hover_text("Open or refresh the card");
                                    if open.clicked()
                                        || (input.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                                    {
                                        self.stop();
                                        self.open_card(true);
                                    }
                                });
                            });
                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                ui.label("SP-404SX Bank");
                                let previous = self.bank;
                                egui::ComboBox::from_id_salt("bank")
                                    .selected_text(self.bank.to_string())
                                    .width(68.0)
                                    .show_ui(ui, |ui| {
                                        for bank in 'A'..='J' {
                                            ui.selectable_value(
                                                &mut self.bank,
                                                bank,
                                                bank.to_string(),
                                            );
                                        }
                                    });
                                if self.bank != previous {
                                    self.selected = None;
                                }
                            });
                        });
                        ui.add_space(14.0);
                        ui.vertical_centered(|ui| {
                            let (panel, _) =
                                ui.allocate_exact_size(Vec2::new(224.0, 150.0), Sense::hover());
                            for row in 0..3 {
                                for column in 0..4 {
                                    let number = (row * 4 + column + 1) as u8;
                                    let pos = panel.min
                                        + Vec2::new(
                                            6.0 + column as f32 * 56.0,
                                            6.0 + row as f32 * 50.0,
                                        );
                                    let rect = Rect::from_min_size(pos, Vec2::new(44.0, 38.0));
                                    let assigned = self
                                        .card
                                        .as_ref()
                                        .and_then(|card| card.pad(self.bank, number))
                                        .is_some_and(|pad| pad.file.is_some());
                                    let response = ui.interact(
                                        rect,
                                        ui.id().with(("pad", number)),
                                        Sense::click(),
                                    );
                                    let here = (self.bank, number);
                                    let blink = (ui.input(|input| input.time) * 2.0) as u64 % 2 == 0;
                                    let chosen = self
                                        .export
                                        .as_ref()
                                        .is_some_and(|export| export.pads.contains(&here));
                                    let mark = match self.transfer {
                                        Some(t) if t.source == Some(here) => PadMark::Source,
                                        Some(t) if t.destination == Some(here) => {
                                            PadMark::Destination
                                        }
                                        Some(t) if t.source.is_none() && assigned => {
                                            PadMark::Candidate(blink)
                                        }
                                        Some(t)
                                            if t.source.is_some()
                                                && t.destination.is_none()
                                                && (t.mode == PadMode::Exchange || !assigned) =>
                                        {
                                            PadMark::Candidate(blink)
                                        }
                                        None if chosen => PadMark::Chosen,
                                        None if self.export.is_some() && assigned => {
                                            PadMark::Candidate(blink)
                                        }
                                        _ => PadMark::None,
                                    };
                                    paint_pad(
                                        ui,
                                        rect,
                                        number,
                                        assigned,
                                        self.selected == Some(number),
                                        mark,
                                    );
                                    if response.clicked() {
                                        if self.transfer.is_some() {
                                            self.pick_pad(number);
                                        } else if self.export.is_some() {
                                            self.toggle_export_pad(number);
                                        } else {
                                            self.selected = Some(number);
                                            if assigned && response.double_clicked() {
                                                self.play(number);
                                            } else if assigned
                                                && self.playing == Some((self.bank, number))
                                            {
                                                self.stop();
                                            } else if !assigned {
                                                self.import(number);
                                            }
                                        }
                                    }
                                }
                            }
                        });
                        ui.horizontal_wrapped(|ui| match self.transfer {
                            None if self.export.is_some() => self.export_controls(ui),
                            None => {
                                ui.label("Pads:");
                                let enabled = self.card.is_some();
                                if ui
                                    .add_enabled(enabled, egui::Button::new("Copy"))
                                    .on_hover_text(
                                        "Copy a sample to an empty pad: press the source pad, \
                                         then the destination pad, then REC",
                                    )
                                    .clicked()
                                {
                                    self.start_transfer(PadMode::Copy);
                                }
                                if ui
                                    .add_enabled(enabled, egui::Button::new("Exchange"))
                                    .on_hover_text(
                                        "Swap two samples (or move one to an empty pad): press \
                                         both pads, then REC",
                                    )
                                    .clicked()
                                {
                                    self.start_transfer(PadMode::Exchange);
                                }
                                if ui
                                    .add_enabled(enabled, egui::Button::new("Library"))
                                    .on_hover_text(
                                        "Export pads or audio files to LIBRARY/<folder> on the \
                                         card, for the sampler's sample browser; pads are not \
                                         changed",
                                    )
                                    .clicked()
                                {
                                    self.start_export();
                                }
                                let in_bank = self.sample_count(Some(self.bank));
                                let on_card = self.sample_count(None);
                                let mut clear = None;
                                ui.add_enabled_ui(on_card > 0, |ui| {
                                    ui.menu_button("Clear", |ui| {
                                        if ui
                                            .add_enabled(
                                                in_bank > 0,
                                                egui::Button::new(format!(
                                                    "Clear bank {} ({in_bank})",
                                                    self.bank
                                                )),
                                            )
                                            .clicked()
                                        {
                                            clear = Some(Some(self.bank));
                                            ui.close_menu();
                                        }
                                        if ui
                                            .button(format!("Clear all pads ({on_card})"))
                                            .clicked()
                                        {
                                            clear = Some(None);
                                            ui.close_menu();
                                        }
                                    })
                                    .response
                                    .on_hover_text(
                                        "Delete every sample in this bank, or on the whole card",
                                    );
                                });
                                if let Some(bank) = clear {
                                    self.clear_pads(bank, Self::confirm);
                                }
                            }
                            Some(transfer) => {
                                ui.ctx()
                                    .request_repaint_after(std::time::Duration::from_millis(250));
                                ui.label(
                                    egui::RichText::new(match transfer.mode {
                                        PadMode::Copy => "CPY",
                                        PadMode::Exchange => "CHG",
                                    })
                                    .monospace()
                                    .strong()
                                    .color(Color32::from_rgb(255, 150, 30)),
                                );
                                let ready = transfer.source.is_some() && transfer.destination.is_some();
                                if rec_button(ui, ready) {
                                    self.finish_transfer();
                                }
                                if ui.button("Cancel").clicked() {
                                    self.cancel_transfer();
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    self.card.is_some()
                                        && self.selected.is_some()
                                        && self.transfer.is_none()
                                        && self.export.is_none(),
                                    egui::Button::new("Import").min_size(Vec2::new(75.0, 23.0)),
                                )
                                .clicked()
                            {
                                if let Some(number) = self.selected {
                                    self.import(number);
                                }
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let can_delete = self.transfer.is_none()
                                        && self.export.is_none()
                                        && self.selected.is_some_and(|number| {
                                        self.card
                                            .as_ref()
                                            .and_then(|card| card.pad(self.bank, number))
                                            .is_some_and(|pad| pad.file.is_some())
                                    });
                                    if ui
                                        .add_enabled(
                                            can_delete,
                                            egui::Button::new("Delete")
                                                .min_size(Vec2::new(75.0, 23.0)),
                                        )
                                        .clicked()
                                    {
                                        if let Some(number) = self.selected {
                                            self.delete(number);
                                        }
                                    }
                                    if ui
                                        .add_enabled(
                                            can_delete,
                                            egui::Button::new("Edit")
                                                .min_size(Vec2::new(60.0, 23.0)),
                                        )
                                        .clicked()
                                    {
                                        if let Some(number) = self.selected {
                                            self.edit(number);
                                        }
                                    }
                                },
                            );
                        });
                        ui.horizontal(|ui| {
                            if ui
                                .add(egui::Button::new("Stop").min_size(Vec2::new(75.0, 23.0)))
                                .clicked()
                            {
                                self.stop();
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new("Exit")
                                                .min_size(Vec2::new(75.0, 23.0)),
                                        )
                                        .clicked()
                                    {
                                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.label("Click an empty pad to import; double-click to play.");
                        if !self.message.is_empty() {
                            ui.label(&self.message);
                        }
                    });
            });
        if let Some(mut editor) = self.editor.take() {
            let title = format!("Sample editor — {}{}", editor.pad.bank, editor.pad.number);
            let action = ctx.show_viewport_immediate(
                editor_viewport,
                egui::ViewportBuilder::default()
                    .with_title(title)
                    .with_inner_size([900.0, 650.0])
                    .with_min_inner_size([500.0, 400.0]),
                |ctx, class| editor.show(ctx, class),
            );
            match action {
                EditorAction::None => self.editor = Some(editor),
                EditorAction::Close => {
                    if editor.has_unsaved_changes()
                        && !Self::confirm("Discard edits?", "Discard the unsaved sample edits?")
                    {
                        self.editor = Some(editor);
                    }
                }
                EditorAction::CopyStems(files) => {
                    let message = self.copy_stems_to_free_pads(&editor, files);
                    editor.set_message(message);
                    self.editor = Some(editor);
                }
                EditorAction::Save => {
                    if !Self::confirm("Save pad?", "Save the edited sample and pad settings?") {
                        self.editor = Some(editor);
                        return;
                    }
                    let result = (|| -> Result<(), String> {
                        let card = self.card.as_mut().ok_or("Card is not open")?;
                        if card.root != editor.root {
                            return Err("Card changed since the editor was opened".into());
                        }
                        let temp = if editor.sample.audio_changed() {
                            let temp = tempfile::Builder::new()
                                .suffix(".wav")
                                .tempfile()
                                .map_err(|e| format!("Could not create edited sample: {e}"))?;
                            editor
                                .sample
                                .write_wav(temp.path())
                                .map_err(|e| format!("Could not write edited sample: {e}"))?;
                            Some(temp)
                        } else {
                            None
                        };
                        card.save_edited_pad(
                            editor.pad.bank,
                            editor.pad.number,
                            temp.as_ref().map(|file| file.path()),
                            editor.original.path(),
                            editor.sample.play_range(),
                            editor.sample.settings(),
                        )
                        .map_err(|e| e.to_string())
                    })();
                    match result {
                        Ok(()) => {
                            self.message = format!(
                                "Saved edited sample to {}{}.",
                                editor.pad.bank, editor.pad.number
                            )
                        }
                        Err(error) => {
                            editor.set_message(format!("Save failed: {error}"));
                            self.editor = Some(editor);
                        }
                    }
                }
            }
        }
    }
}

/// The first `count` empty pads, scanning banks from `start_bank` and wrapping around.
fn free_pads(card: &Card, start_bank: char, count: usize) -> Vec<(char, u8)> {
    let first = (start_bank as u8).saturating_sub(b'A') as usize % 10;
    (0..10)
        .map(|i| (b'A' + ((first + i) % 10) as u8) as char)
        .flat_map(|bank| (1..=12u8).map(move |number| (bank, number)))
        .filter(|(bank, number)| card.pad(*bank, *number).is_some_and(|pad| pad.file.is_none()))
        .take(count)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app(initial_root: Option<String>, settings: &Path) -> App {
        let ctx = egui::Context::default();
        let skin = ctx.load_texture("test skin", skin_image().unwrap(), skin_texture_options());
        App::new(initial_root, skin, Ok(settings.to_owned()))
    }

    fn create_card(root: &Path) {
        let sample_dir = root.join("ROLAND/SP-404SX/SMPL");
        std::fs::create_dir_all(&sample_dir).unwrap();
        std::fs::write(sample_dir.join("PAD_INFO.BIN"), vec![0; 3840]).unwrap();
    }

    #[test]
    fn embedded_icon_is_valid() {
        let icon =
            eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png")).unwrap();
        assert_eq!((icon.width, icon.height), (256, 256));
    }

    #[test]
    fn skin_shows_header_without_distortion_or_cropping() {
        let image = skin_image().unwrap();
        let image_size = Vec2::new(image.size[0] as f32, image.size[1] as f32);
        for size in [
            Vec2::new(310.0, 340.0),
            Vec2::new(800.0, 300.0),
            Vec2::new(300.0, 800.0),
        ] {
            let window = Rect::from_min_size(Pos2::new(10.0, 20.0), size);
            let rect = skin_rect(window, image_size);
            assert!(window.contains_rect(rect));
            assert!((rect.width() / rect.height() - image_size.x / image_size.y).abs() < 0.0001);
            assert_eq!(rect.center().x, window.center().x);
            assert_eq!(rect.top(), window.top());
            assert!(header_bottom(rect) > rect.top());
            assert!(header_bottom(rect) < rect.bottom());
            assert!(skin_fill_rect(window, image_size).contains_rect(window));
        }
    }

    #[test]
    fn selecting_a_folder_opens_the_card() {
        let root = tempfile::tempdir().unwrap();
        create_card(root.path());
        let mut app = test_app(None, &root.path().join("settings/last-card"));

        app.open_selected_card(root.path());

        assert_eq!(app.root, root.path().to_str().unwrap());
        assert!(app.card.is_some());
        assert_eq!(app.message, "Card opened.");
    }

    #[test]
    fn selecting_an_invalid_folder_reports_the_error() {
        let root = tempfile::tempdir().unwrap();
        let mut app = test_app(None, &root.path().join("settings/last-card"));

        app.open_selected_card(root.path());

        assert!(app.card.is_none());
        assert!(app.message.contains("PAD_INFO.BIN"));
    }

    #[test]
    fn remembers_successful_selection_and_restores_it() {
        let temp = tempfile::tempdir().unwrap();
        let card = temp.path().join("card");
        let settings = temp.path().join("settings/last-card");
        create_card(&card);
        let mut app = test_app(None, &settings);
        app.open_selected_card(&card);
        drop(app);

        let restored = test_app(None, &settings);
        assert_eq!(restored.root, card.to_str().unwrap());
        assert!(restored.card.is_some());
    }

    #[test]
    fn failed_selection_does_not_replace_last_good_folder() {
        let temp = tempfile::tempdir().unwrap();
        let card = temp.path().join("card");
        let settings = temp.path().join("settings/last-card");
        create_card(&card);
        let mut app = test_app(None, &settings);
        app.open_selected_card(&card);
        app.open_selected_card(&temp.path().join("missing"));

        assert!(app.card.is_none());
        assert!(app.message.contains("PAD_INFO.BIN"));
        let restored = test_app(None, &settings);
        assert_eq!(restored.root, card.to_str().unwrap());
        assert!(restored.card.is_some());
    }

    #[test]
    fn explicit_card_takes_precedence_and_becomes_last_used() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        let settings = temp.path().join("settings/last-card");
        create_card(&first);
        create_card(&second);
        test_app(None, &settings).open_selected_card(&first);

        let explicit = test_app(Some(second.to_str().unwrap().to_owned()), &settings);
        assert!(explicit.card.is_some());
        assert_eq!(explicit.root, second.to_str().unwrap());
        let restored = test_app(None, &settings);
        assert_eq!(restored.root, second.to_str().unwrap());
    }

    #[test]
    fn missing_remembered_card_remains_visible_with_error() {
        let temp = tempfile::tempdir().unwrap();
        let card = temp.path().join("missing");
        let settings = temp.path().join("settings/last-card");
        save_last_card(&settings, card.to_str().unwrap()).unwrap();

        let app = test_app(None, &settings);
        assert_eq!(app.root, card.to_str().unwrap());
        assert!(app.card.is_none());
        assert!(app.message.contains("PAD_INFO.BIN"));
        assert_eq!(read_last_card(&settings).unwrap().unwrap(), app.root);
    }

    #[test]
    fn settings_failures_are_visible() {
        let temp = tempfile::tempdir().unwrap();
        let card = temp.path().join("card");
        create_card(&card);
        let mut app = test_app(None, temp.path());
        assert!(app
            .message
            .contains("Could not read remembered card folder"));

        app.open_selected_card(&card);
        assert!(app.card.is_some());
        assert!(app.message.contains("Could not remember card folder"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_utf8_folder_without_changing_the_card() {
        use std::os::unix::ffi::OsStringExt;

        let temp = tempfile::tempdir().unwrap();
        let mut app = test_app(None, &temp.path().join("settings/last-card"));
        app.root = "previous".into();
        let path = std::ffi::OsString::from_vec(vec![b'/', 0xff]);

        app.open_selected_card(Path::new(&path));

        assert_eq!(app.root, "previous");
        assert!(app.message.contains("not valid UTF-8"));
    }
    fn app_with_samples(root: &Path, pads: &[&str]) -> App {
        create_card(root);
        for name in pads {
            std::fs::write(root.join("ROLAND/SP-404SX/SMPL").join(name), b"x").unwrap();
        }
        test_app(
            Some(root.to_str().unwrap().to_owned()),
            &root.join("settings/last-card"),
        )
    }

    #[test]
    fn copy_flow_picks_source_then_empty_destination_then_waits_for_rec() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app_with_samples(temp.path(), &["A0000001.WAV", "A0000003.WAV"]);
        app.start_transfer(PadMode::Copy);

        app.pick_pad(2); // empty pad cannot be a source
        assert!(app.transfer.unwrap().source.is_none());
        app.pick_pad(1);
        assert_eq!(app.transfer.unwrap().source, Some(('A', 1)));
        app.pick_pad(3); // occupied destination is refused for copy
        assert!(app.transfer.unwrap().destination.is_none());
        assert!(app.message.contains("empty destination"));
        app.pick_pad(2);
        assert_eq!(app.transfer.unwrap().destination, Some(('A', 2)));
        assert!(app.message.contains("Press REC"));

        app.pick_pad(1); // pressing the source again starts over
        let transfer = app.transfer.unwrap();
        assert!(transfer.source.is_none() && transfer.destination.is_none());

        app.cancel_transfer();
        assert!(app.transfer.is_none());
    }

    #[test]
    fn free_pads_skip_occupied_pads_and_wrap_banks() {
        let temp = tempfile::tempdir().unwrap();
        let app = app_with_samples(temp.path(), &["B0000001.WAV", "B0000003.WAV", "A0000001.WAV"]);
        let card = app.card.as_ref().unwrap();
        assert_eq!(free_pads(card, 'B', 3), vec![('B', 2), ('B', 4), ('B', 5)]);
        assert_eq!(free_pads(card, 'J', 2), vec![('J', 1), ('J', 2)]);
        assert_eq!(free_pads(card, 'A', 1), vec![('A', 2)]);
        assert_eq!(free_pads(card, 'A', 200).len(), 117);
    }

    #[test]
    fn library_flow_toggles_assigned_pads_across_banks() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app_with_samples(
            temp.path(),
            &["A0000001.WAV", "A0000003.WAV", "B0000002.WAV"],
        );
        app.selected = Some(1);
        app.start_export();
        assert_eq!(app.export.as_ref().unwrap().pads, vec![('A', 1)]);
        app.toggle_export_pad(2); // empty pads cannot be exported
        assert!(app.message.contains("empty"));
        app.toggle_export_pad(3);
        app.bank = 'B';
        app.toggle_export_pad(2);
        assert_eq!(
            app.export.as_ref().unwrap().pads,
            vec![('A', 1), ('A', 3), ('B', 2)]
        );
        app.bank = 'A';
        app.toggle_export_pad(1); // pressing a chosen pad again removes it
        assert_eq!(app.export.as_ref().unwrap().pads, vec![('A', 3), ('B', 2)]);
        assert!(app.message.contains("A3, B2"));
        app.cancel_export();
        assert!(app.export.is_none());
    }

    #[test]
    fn library_export_asks_before_replacing_files() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app_with_samples(temp.path(), &[]);
        let source = temp.path().join("Kick.flac");
        let status = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i"])
            .arg("sine=frequency=440:sample_rate=22050:duration=0.05")
            .arg(&source)
            .status()
            .unwrap();
        assert!(status.success());
        let exported = temp.path().join("LIBRARY/Drums/Kick.WAV");
        let sources = || vec![LibrarySource::File(source.clone())];

        app.start_export();
        app.export.as_mut().unwrap().folder = "a:b".into();
        app.export_sources(sources(), |_, _| panic!("nothing to replace"));
        assert!(app.message.contains("Export failed"));
        assert!(app.export.is_some());

        app.export.as_mut().unwrap().folder = "Drums".into();
        app.export_sources(sources(), |_, _| panic!("nothing to replace"));
        assert!(app.export.is_none());
        assert!(app.message.contains("Exported 1 file(s) to LIBRARY/Drums"));
        let first = std::fs::read(&exported).unwrap();
        assert_eq!(&first[36..40], b"data"); // a plain 44-byte WAV header

        std::fs::write(&exported, b"older").unwrap();
        app.start_export();
        app.export.as_mut().unwrap().folder = "Drums".into();
        app.export_sources(sources(), |_, question| {
            assert!(question.contains("Kick.WAV"));
            false
        });
        assert_eq!(app.message, "Nothing exported.");
        assert_eq!(std::fs::read(&exported).unwrap(), b"older");
        app.export_sources(sources(), |_, _| true);
        assert_eq!(std::fs::read(&exported).unwrap(), first);
        let card = app.card.as_ref().unwrap();
        assert!(card.pads().iter().all(|pad| pad.file.is_none()));
    }

    #[test]
    fn clearing_asks_first_and_counts_the_samples() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app_with_samples(
            temp.path(),
            &["A0000001.WAV", "A0000005.WAV", "C0000002.WAV"],
        );
        let smpl = temp.path().join("ROLAND/SP-404SX/SMPL");
        app.selected = Some(1);
        assert_eq!(app.sample_count(Some('A')), 2);
        assert_eq!(app.sample_count(None), 3);

        app.clear_pads(Some('A'), |_, question| {
            assert!(question.contains("all 2 sample(s) in bank A"));
            false
        });
        assert!(smpl.join("A0000001.WAV").exists());
        assert_eq!(app.selected, Some(1));

        app.clear_pads(Some('A'), |_, _| true);
        assert_eq!(app.message, "Deleted 2 sample(s) in bank A.");
        assert!(!smpl.join("A0000001.WAV").exists());
        assert!(!smpl.join("A0000005.WAV").exists());
        assert!(smpl.join("C0000002.WAV").exists());
        assert_eq!(app.selected, None);

        app.clear_pads(None, |_, question| {
            assert!(question.contains("all 1 sample(s) on the card"));
            true
        });
        assert_eq!(app.message, "Deleted 1 sample(s) on the card.");
        assert_eq!(app.sample_count(None), 0);
    }

    #[test]
    fn exchange_flow_accepts_occupied_destination_and_different_bank() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = app_with_samples(temp.path(), &["A0000001.WAV", "B0000004.WAV"]);
        app.start_transfer(PadMode::Exchange);
        app.pick_pad(1);
        app.bank = 'B';
        app.pick_pad(4);
        let transfer = app.transfer.unwrap();
        assert_eq!(transfer.source, Some(('A', 1)));
        assert_eq!(transfer.destination, Some(('B', 4)));
    }
}

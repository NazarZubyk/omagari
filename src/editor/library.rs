//! The LIBRARY window: the texture library (`crate::texture_library`) with
//! thumbnails, search by words, a purpose filter, adding a texture to the
//! project (an import, [`Action::ImportFiles`]) and editing its catalog
//! entry (description, tags, purpose) — the same entries the MCP tools
//! `search_textures` and `describe_library_texture` read and write.
//!
//! Thumbnails are decoded on a background thread only for the tiles on
//! screen, at [`THUMB_SIZE`], so a large library stays light.

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;
use bevy::tasks::{futures::check_ready, AsyncComputeTaskPool, Task};
use bevy_egui::egui::{self, RichText};
use bevy_egui::EguiUserTextures;
use image::RgbaImage;
use omagari::format::TexturePurpose;

use super::actions::Action;
use super::assets::egui_image;
use super::session::EditorSession;
use crate::asset_library as library;
use crate::texture_library::{self, Entry, TextureLibrary};

/// Largest side of the decoded thumbnails.
const THUMB_SIZE: u32 = 128;
/// Size of a tile's picture in the grid (points).
const TILE: f32 = 84.0;
/// Size of the picture in the details (points).
const DETAIL: f32 = 200.0;
/// Thumbnails decoded at the same time.
const MAX_LOADING: usize = 12;

enum Thumb {
    Loading(Task<Result<RgbaImage, String>>),
    Ready(egui::TextureId, Handle<Image>, egui::Vec2),
    Failed(String),
}

/// The selected texture's entry being edited.
#[derive(Clone, PartialEq)]
struct Draft {
    file: String,
    purpose: TexturePurpose,
    tileable: Option<bool>,
    tags: String,
    description: String,
    channels: String,
    /// Size and layout, read when the texture was selected.
    info: String,
    /// Measured facts (MEASURE).
    facts: Option<String>,
}

impl Draft {
    fn new(library: &TextureLibrary, file: &str) -> Self {
        let item = library.item(file);
        let entry = item.and_then(|i| i.entry.clone());
        let purpose = item.map(|i| i.purpose()).unwrap_or_default();
        Draft {
            file: file.to_string(),
            purpose,
            tileable: entry.as_ref().and_then(|e| e.tileable),
            tags: entry.as_ref().map(|e| e.tags.join(", ")).unwrap_or_default(),
            description: entry.as_ref().map(|e| e.description.clone()).unwrap_or_default(),
            channels: entry.as_ref().and_then(|e| e.channels.clone()).unwrap_or_default(),
            info: library.info(file).map(|i| i.describe()).unwrap_or_else(|| "not inspected".into()),
            facts: None,
        }
    }

    fn entry(&self) -> Entry {
        Entry {
            file: self.file.clone(),
            purpose: self.purpose,
            tileable: if self.purpose == TexturePurpose::Sprite { None } else { self.tileable },
            tags: self.tags.split(',').map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect(),
            description: self.description.trim().to_string(),
            channels: Some(self.channels.trim().to_string()).filter(|c| !c.is_empty()),
        }
    }
}

/// State of the LIBRARY window.
#[derive(Resource, Default)]
pub struct LibraryBrowser {
    /// Read when the window opens; RESCAN reads it again.
    library: Option<TextureLibrary>,
    search: String,
    purpose: Option<TexturePurpose>,
    undescribed_only: bool,
    draft: Option<Draft>,
    message: Option<String>,
    thumbs: HashMap<String, Thumb>,
    /// Library files whose tiles were on screen since the last update.
    wanted: HashSet<String>,
    /// Thumbnails to free (after RESCAN).
    stale: Vec<Handle<Image>>,
}

impl LibraryBrowser {
    fn thumb(&mut self, file: &str) -> Option<(egui::TextureId, egui::Vec2)> {
        self.wanted.insert(file.to_string());
        match self.thumbs.get(file) {
            Some(Thumb::Ready(id, _, size)) => Some((*id, *size)),
            _ => None,
        }
    }

    fn failed(&self, file: &str) -> Option<&str> {
        match self.thumbs.get(file) {
            Some(Thumb::Failed(message)) => Some(message),
            _ => None,
        }
    }

    fn select(&mut self, file: &str) {
        if let Some(library) = &self.library {
            self.draft = Some(Draft::new(library, file));
        }
    }
}

/// Decodes the thumbnails of the tiles on screen and collects finished ones.
pub fn update_library_thumbnails(
    mut browser: ResMut<LibraryBrowser>,
    mut images: ResMut<Assets<Image>>,
    mut textures: ResMut<EguiUserTextures>,
) {
    let browser = &mut *browser;
    for handle in browser.stale.drain(..) {
        textures.remove_image(&handle);
    }
    let Some(dir) = browser.library.as_ref().map(|l| l.dir.clone()) else {
        return;
    };
    let mut loading = browser.thumbs.values().filter(|t| matches!(t, Thumb::Loading(_))).count();
    let mut wanted: Vec<String> = browser.wanted.drain().filter(|f| !browser.thumbs.contains_key(f)).collect();
    wanted.sort();
    for file in wanted {
        if loading >= MAX_LOADING {
            break;
        }
        let path = dir.join(&file);
        let task = AsyncComputeTaskPool::get().spawn(async move {
            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
            library::decode_preview(&bytes, THUMB_SIZE).map(|p| p.pixels)
        });
        browser.thumbs.insert(file, Thumb::Loading(task));
        loading += 1;
    }
    for thumb in browser.thumbs.values_mut() {
        let Thumb::Loading(task) = thumb else { continue };
        let Some(result) = check_ready(task) else { continue };
        *thumb = match result {
            Ok(pixels) => {
                let size = egui::vec2(pixels.width() as f32, pixels.height() as f32);
                let (id, handle) = egui_image(&pixels, false, &mut images, &mut textures);
                Thumb::Ready(id, handle, size)
            }
            Err(message) => Thumb::Failed(message),
        };
    }
}

/// Drops the thumbnails (RESCAN: files may have changed); the next update
/// frees their textures.
fn clear_thumbnails(browser: &mut LibraryBrowser) {
    for (_, thumb) in browser.thumbs.drain() {
        if let Thumb::Ready(_, handle, _) = thumb {
            browser.stale.push(handle);
        }
    }
}

/// A picture fitted into a `size` square on a dark background (the
/// textures are mostly white shapes on black).
fn paint_picture(ui: &egui::Ui, rect: egui::Rect, picture: Option<(egui::TextureId, egui::Vec2)>, failed: Option<&str>) {
    ui.painter().rect_filled(rect, 2.0, egui::Color32::from_gray(24));
    match picture {
        Some((id, size)) => {
            let scale = rect.width().min(rect.height()) / size.x.max(size.y);
            let inner = egui::Rect::from_center_size(rect.center(), size * scale);
            egui::Image::new((id, size * scale)).paint_at(ui, inner);
        }
        None if failed.is_some() => {
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "?", egui::FontId::proportional(28.0), egui::Color32::GRAY);
        }
        None => {}
    }
}

/// Shows the window while `session.library_open`.
pub fn library_window(ctx: &egui::Context, browser: &mut LibraryBrowser, session: &mut EditorSession) {
    if browser.library.is_none() {
        browser.library = Some(TextureLibrary::open());
    }
    // A library file is selected and searched for by its name; other text
    // is a search.
    if let Some(query) = session.library_query.take() {
        let file = browser.library.as_ref().and_then(|l| l.resolve(query.trim())).map(|i| (i.file.clone(), i.name().to_string()));
        match file {
            Some((file, name)) => {
                browser.search = name.trim_end_matches(".png").to_string();
                browser.select(&file);
            }
            None => browser.search = query,
        }
    }
    let mut open = true;
    egui::Window::new("📚 Texture library")
        .open(&mut open)
        .default_size([820.0, 600.0])
        .resizable(true)
        .collapsible(false)
        .show(ctx, |ui| {
            header(ui, browser);
            ui.separator();
            ui.horizontal_top(|ui| {
                // Capped, or the wrapping grid stretches the window over the screen.
                let grid_width = (ui.available_width() - 290.0).clamp(200.0, 760.0);
                ui.vertical(|ui| {
                    ui.set_width(grid_width);
                    grid(ui, browser, session);
                });
                ui.separator();
                ui.vertical(|ui| details(ui, browser, session));
            });
        });
    session.library_open = open;
}

/// The folder, counts, catalog problems and what to do when it is empty.
fn library_summary(ui: &mut egui::Ui, library: &TextureLibrary) {
    let described = library.items.iter().filter(|i| i.described()).count();
    ui.label(
        RichText::new(format!(
            "{} — {} textures, {} described. Not part of any project: ➕ ADD TO PROJECT copies one into the game assets folder.",
            library.dir.display(),
            library.items.len(),
            described
        ))
        .weak()
        .small(),
    );
    if let Some(problem) = &library.problem {
        ui.colored_label(super::problems::ERROR, format!("The catalog could not be read: {}", problem));
    }
    if library.items.is_empty() {
        ui.label(format!(
            "The library is empty: put texture files into {} (a subfolder per pack) and press RESCAN. \
             Its folder is set by `texture_library` in omagari_settings.ron.",
            library.dir.display()
        ));
    }
}

fn header(ui: &mut egui::Ui, browser: &mut LibraryBrowser) {
    if let Some(library) = &browser.library {
        library_summary(ui, library);
    }
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut browser.search)
                .hint_text("search: smoke, ring, lightning, hexagon…")
                .desired_width(260.0),
        )
        .on_hover_text("Words matched against the tags, file names and descriptions; the best matches come first.");
        if !browser.search.is_empty() && ui.small_button("✖").on_hover_text("Clear the search").clicked() {
            browser.search.clear();
        }
        let label = browser.purpose.map(|p| p.name()).unwrap_or("All purposes");
        egui::ComboBox::from_id_salt("library_purpose").selected_text(label).show_ui(ui, |ui| {
            ui.selectable_value(&mut browser.purpose, None, "All purposes");
            for purpose in TexturePurpose::ALL {
                ui.selectable_value(&mut browser.purpose, Some(purpose), purpose.name());
            }
        });
        ui.checkbox(&mut browser.undescribed_only, "only not described")
            .on_hover_text("Textures without a description yet (new downloads)");
        if ui.button("⟳ RESCAN").on_hover_text("Read the folder and the catalog again (after adding files)").clicked() {
            browser.library = Some(TextureLibrary::open());
            clear_thumbnails(browser);
            let file = browser.draft.as_ref().map(|d| d.file.clone());
            browser.draft = None;
            if let Some(file) = file {
                browser.select(&file);
            }
        }
    });
}

fn grid(ui: &mut egui::Ui, browser: &mut LibraryBrowser, session: &mut EditorSession) {
    let Some(library) = &browser.library else { return };
    let files: Vec<(String, String, String, bool)> = library
        .search(&browser.search, browser.purpose)
        .into_iter()
        .filter(|i| !browser.undescribed_only || !i.described())
        .map(|i| {
            let hover = match &i.entry {
                Some(e) if !e.description.is_empty() => format!("{}\n{}\nTags: {}", i.file, e.description, e.tags.join(", ")),
                _ => format!("{}\nNot described yet", i.file),
            };
            (i.file.clone(), i.name().to_string(), hover, i.described())
        })
        .collect();
    ui.label(RichText::new(format!("{} shown · click to see, double-click to add to the project", files.len())).weak().small());
    let selected = browser.draft.as_ref().map(|d| d.file.clone());
    egui::ScrollArea::vertical().id_salt("library_grid").auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for (file, name, hover, described) in files.iter() {
                let (rect, response) = ui.allocate_exact_size(egui::vec2(TILE + 6.0, TILE + 22.0), egui::Sense::click());
                if ui.is_rect_visible(rect) {
                    if selected.as_deref() == Some(file.as_str()) {
                        ui.painter().rect_filled(rect, 3.0, ui.visuals().selection.bg_fill.gamma_multiply(0.5));
                    } else if response.hovered() {
                        ui.painter().rect_filled(rect, 3.0, ui.visuals().widgets.hovered.bg_fill);
                    }
                    let picture_rect = egui::Rect::from_min_size(rect.min + egui::vec2(3.0, 3.0), egui::vec2(TILE, TILE));
                    let picture = browser.thumb(file);
                    paint_picture(ui, picture_rect, picture, browser.failed(file));
                    let mut text = name.trim_end_matches(".png").to_string();
                    if text.chars().count() > 14 {
                        text = format!("{}…", text.chars().take(13).collect::<String>());
                    }
                    let color = if *described { ui.visuals().text_color() } else { super::problems::WARNING };
                    ui.painter().text(
                        egui::pos2(rect.center().x, rect.max.y - 9.0),
                        egui::Align2::CENTER_CENTER,
                        text,
                        egui::FontId::proportional(11.0),
                        color,
                    );
                }
                let response = response.on_hover_text(hover);
                if response.clicked() {
                    browser.select(file);
                }
                if response.double_clicked() {
                    if let Some(library) = &browser.library {
                        session.actions.push(Action::ImportFiles(vec![library.path_of(file)]));
                        browser.message = Some(format!("Added {} to the project (see the ASSETS tab)", name));
                    }
                }
            }
        });
    });
}

fn details(ui: &mut egui::Ui, browser: &mut LibraryBrowser, session: &mut EditorSession) {
    ui.set_width(280.0);
    let Some(mut draft) = browser.draft.clone() else {
        ui.label(RichText::new("Click a texture to see what it is for, add it to the project or describe it.").weak());
        if let Some(message) = &browser.message {
            ui.label(message);
        }
        return;
    };
    let Some(library) = &browser.library else { return };
    let saved = Draft { info: draft.info.clone(), facts: draft.facts.clone(), ..Draft::new(library, &draft.file) };
    let pack = library.pack(&draft.file).cloned();
    let path = library.path_of(&draft.file);

    egui::ScrollArea::vertical().id_salt("library_details").show(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(DETAIL, DETAIL), egui::Sense::hover());
        let picture = browser.thumb(&draft.file);
        paint_picture(ui, rect, picture, browser.failed(&draft.file));
        ui.label(RichText::new(&draft.file).strong());
        ui.label(RichText::new(&draft.info).small());
        if let Some(pack) = &pack {
            ui.label(RichText::new(format!("{} — {}", pack.name, pack.license)).small().weak())
                .on_hover_text(&pack.notes);
        }
        if ui
            .button("➕ ADD TO PROJECT")
            .on_hover_text("Import it like a dropped file: copied into the game assets folder (vfx/textures/) with this purpose")
            .clicked()
        {
            session.actions.push(Action::ImportFiles(vec![path.clone()]));
            browser.message = Some(format!("Added {} to the project (see the ASSETS tab)", draft.file));
        }
        if let Some(message) = &browser.message {
            ui.label(RichText::new(message).small());
        }
        ui.separator();

        ui.label(RichText::new("Catalog entry").strong())
            .on_hover_text("What the texture is, in words: the search, this window and AI agents (MCP) use it instead of the picture");
        ui.horizontal(|ui| {
            ui.label("Purpose");
            egui::ComboBox::from_id_salt("library_entry_purpose").selected_text(draft.purpose.name()).show_ui(ui, |ui| {
                for purpose in TexturePurpose::ALL {
                    ui.selectable_value(&mut draft.purpose, purpose, purpose.name());
                }
            });
        })
        .response
        .on_hover_text("The purpose it gets in a project: Sprite (pictures on particles), Noise (tiling patterns), Mask, Gradient (colour ramps)");
        if draft.purpose != TexturePurpose::Sprite {
            ui.horizontal(|ui| {
                ui.label("Tileable");
                let text = match draft.tileable {
                    None => "not known",
                    Some(true) => "yes",
                    Some(false) => "no (seam)",
                };
                egui::ComboBox::from_id_salt("library_entry_tileable").selected_text(text).show_ui(ui, |ui| {
                    ui.selectable_value(&mut draft.tileable, None, "not known");
                    ui.selectable_value(&mut draft.tileable, Some(true), "yes");
                    ui.selectable_value(&mut draft.tileable, Some(false), "no (seam)");
                });
            });
        }
        ui.label("Description");
        ui.add(
            egui::TextEdit::multiline(&mut draft.description)
                .hint_text("What it looks like, then what it is good for")
                .desired_rows(4)
                .desired_width(f32::INFINITY),
        );
        ui.label("Tags (comma separated)");
        ui.add(egui::TextEdit::singleline(&mut draft.tags).hint_text("smoke, puff, soft").desired_width(f32::INFINITY));
        ui.label("Channels (channel-packed only)");
        ui.add(
            egui::TextEdit::singleline(&mut draft.channels)
                .hint_text("R: clouds; G: cells; B: streaks")
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            let changed = draft.entry() != saved.entry();
            if ui
                .add_enabled(changed && !draft.description.trim().is_empty(), egui::Button::new("💾 SAVE"))
                .on_hover_text(format!("Write the entry to {}", texture_library::CATALOG_FILE))
                .clicked()
            {
                if let Some(library) = &mut browser.library {
                    browser.message = Some(match library.describe(draft.entry()) {
                        Ok(()) => format!("Saved the description of {}", draft.file),
                        Err(e) => format!("Not saved: {}", e),
                    });
                }
            }
            if ui.add_enabled(changed, egui::Button::new("↺ REVERT")).clicked() {
                draft = Draft { facts: draft.facts.clone(), ..saved.clone() };
            }
            if ui
                .button("📏 MEASURE")
                .on_hover_text("Measure the texture: grayscale or colour, transparency, brightness, sprite or tileable")
                .clicked()
            {
                draft.facts = Some(
                    std::fs::read(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|b| texture_library::texture_facts(&b))
                        .unwrap_or_else(|e| format!("not readable: {}", e)),
                );
            }
        });
        if let Some(facts) = &draft.facts {
            ui.label(RichText::new(facts).small());
        }
    });
    browser.draft = Some(draft);
}

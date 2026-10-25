//! The texture library, shared by the editor's LIBRARY window and the MCP
//! server: a folder of ready-made textures (`texture_library/` in the
//! working directory, or `texture_library` in `omagari_settings.ron`) with a
//! catalog, `library.ron`, that says in words what every texture looks like
//! and what it is for. Agents cannot see images, so they pick textures by
//! these descriptions; people browse the same entries with thumbnails.
//!
//! A library texture is not part of any project: adding one to a project
//! imports it like any other file (copied into the game assets folder, see
//! [`crate::asset_library::import_file`]), with the purpose its catalog
//! entry gives.
//!
//! Files in the folder without a catalog entry are listed too ("not
//! described"); [`texture_facts`] measures them so an agent can describe
//! them without seeing them.

use std::fs;
use std::path::{Path, PathBuf};

use image::RgbaImage;
use omagari::format::TexturePurpose;
use serde::{Deserialize, Serialize};

use crate::asset_library::{self as library, TextureInfo};
use crate::settings::{OmagariSettings, SETTINGS_FILE};

/// The catalog file in the library folder.
pub const CATALOG_FILE: &str = "library.ron";
/// The library folder when the settings name none (relative to the working
/// directory, the repository root).
pub const DEFAULT_DIR: &str = "texture_library";

/// Written above the catalog when it is saved.
const CATALOG_HEADER: &str = "\
// Omagari texture library catalog: what every texture looks like and what it
// is for, so the editor's LIBRARY window and AI agents (MCP `search_textures`)
// can pick textures without looking at images. Paths are relative to this
// folder. `tileable` = the edges wrap without a seam (measured).
";

/// A pack: the textures in one folder of the library, from one source.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Pack {
    /// Folder relative to the library (`kenney_particles`); its textures
    /// and those of its subfolders belong to the pack.
    pub folder: String,
    pub name: String,
    pub license: String,
    pub url: Option<String>,
    /// What all of the pack's textures have in common (layout, how to use).
    pub notes: String,
}

/// What one texture is.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Entry {
    /// Path relative to the library, with `/`.
    pub file: String,
    /// The purpose it gets when it is added to a project.
    pub purpose: TexturePurpose,
    /// The edges wrap without a seam; `None` = not known (sprites).
    pub tileable: Option<bool>,
    pub tags: Vec<String>,
    /// What it looks like and what it is good for, in plain words.
    pub description: String,
    /// What each channel holds, for channel-packed textures.
    pub channels: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Catalog {
    pub packs: Vec<Pack>,
    pub textures: Vec<Entry>,
}

impl Catalog {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    /// The catalog as RON: one block per pack and texture, tags on one line.
    pub fn to_ron(&self) -> String {
        let s = |v: &str| ron::to_string(v).unwrap_or_else(|_| "\"\"".into());
        let mut out = format!("{}(\n    packs: [\n", CATALOG_HEADER);
        for pack in self.packs.iter() {
            out += &format!("        (\n            folder: {},\n            name: {},\n", s(&pack.folder), s(&pack.name));
            out += &format!("            license: {},\n", s(&pack.license));
            if let Some(url) = &pack.url {
                out += &format!("            url: Some({}),\n", s(url));
            }
            out += &format!("            notes: {},\n        ),\n", s(&pack.notes));
        }
        out += "    ],\n    textures: [\n";
        for entry in self.textures.iter() {
            out += &format!("        (\n            file: {},\n            purpose: {},\n", s(&entry.file), entry.purpose.name());
            if let Some(tileable) = entry.tileable {
                out += &format!("            tileable: Some({}),\n", tileable);
            }
            let tags: Vec<String> = entry.tags.iter().map(|t| s(t)).collect();
            out += &format!("            tags: [{}],\n", tags.join(", "));
            out += &format!("            description: {},\n", s(&entry.description));
            if let Some(channels) = &entry.channels {
                out += &format!("            channels: Some({}),\n", s(channels));
            }
            out += "        ),\n";
        }
        out += "    ],\n)\n";
        out
    }
}

/// A texture file of the library and its catalog entry.
#[derive(Clone, PartialEq, Debug)]
pub struct Item {
    /// Path relative to the library, with `/`.
    pub file: String,
    pub bytes: u64,
    pub entry: Option<Entry>,
}

impl Item {
    pub fn purpose(&self) -> TexturePurpose {
        self.entry
            .as_ref()
            .map(|e| e.purpose)
            .unwrap_or_else(|| library::guess_purpose(&self.file))
    }

    pub fn described(&self) -> bool {
        self.entry.as_ref().is_some_and(|e| !e.description.trim().is_empty())
    }

    /// The file name without folders.
    pub fn name(&self) -> &str {
        self.file.rsplit('/').next().unwrap_or(&self.file)
    }
}

/// The library folder, its catalog and its texture files.
#[derive(Clone, Debug)]
pub struct TextureLibrary {
    pub dir: PathBuf,
    pub catalog: Catalog,
    /// Every texture file of the folder, sorted by path.
    pub items: Vec<Item>,
    /// Why the catalog could not be read (its entries are then missing).
    pub problem: Option<String>,
}

/// Most texture files the library lists.
const MAX_FILES: usize = 5000;

impl TextureLibrary {
    /// The library folder of the settings file (`texture_library`), else
    /// [`DEFAULT_DIR`].
    pub fn configured_dir() -> PathBuf {
        let settings = OmagariSettings::load(Path::new(SETTINGS_FILE));
        settings
            .texture_library
            .filter(|d| !d.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_DIR))
    }

    /// Reads the library at the configured folder.
    pub fn open() -> Self {
        Self::load(&Self::configured_dir())
    }

    /// Reads the catalog of `dir` (missing = empty) and lists its texture
    /// files. A folder that does not exist gives an empty library.
    pub fn load(dir: &Path) -> Self {
        let (catalog, problem) = match fs::read_to_string(dir.join(CATALOG_FILE)) {
            Ok(text) => match Catalog::from_ron(&text) {
                Ok(catalog) => (catalog, None),
                Err(e) => (Catalog::default(), Some(format!("{}: {}", dir.join(CATALOG_FILE).display(), e))),
            },
            Err(_) => (Catalog::default(), None),
        };
        let mut library = TextureLibrary { dir: dir.to_path_buf(), catalog, items: Vec::new(), problem };
        library.rescan();
        library
    }

    /// Lists the folder's texture files again.
    pub fn rescan(&mut self) {
        self.items = library::scan_files(&self.dir, MAX_FILES, library::is_texture_file)
            .into_iter()
            .map(|(file, bytes)| {
                let entry = self.catalog.textures.iter().find(|e| e.file == file).cloned();
                Item { file, bytes, entry }
            })
            .collect();
    }

    pub fn item(&self, file: &str) -> Option<&Item> {
        let file = file.replace('\\', "/");
        self.items.iter().find(|i| i.file == file)
    }

    /// The pack a file belongs to (the one with the longest matching folder).
    pub fn pack(&self, file: &str) -> Option<&Pack> {
        self.catalog
            .packs
            .iter()
            .filter(|p| {
                let folder = p.folder.trim_end_matches('/');
                file.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
            })
            .max_by_key(|p| p.folder.len())
    }

    /// The file on disk.
    pub fn path_of(&self, file: &str) -> PathBuf {
        self.dir.join(file)
    }

    /// The file as a path string with `/` (what `import_asset` takes).
    pub fn display_path(&self, file: &str) -> String {
        self.path_of(file).to_string_lossy().replace('\\', "/")
    }

    /// A library file from a path: relative to the library, or a path to a
    /// file inside it (relative to the working directory or absolute).
    pub fn resolve(&self, path: &str) -> Option<&Item> {
        if let Some(item) = self.item(path) {
            return Some(item);
        }
        let relative = library::relative_game_path(Path::new(path), &self.dir)?;
        self.item(&relative)
    }

    /// Items matching `query` (words in the file name, tags, description,
    /// channels and pack name; best first) and `purpose`. An empty query
    /// keeps every item in path order.
    pub fn search(&self, query: &str, purpose: Option<TexturePurpose>) -> Vec<&Item> {
        let words = query_words(query);
        let mut found: Vec<(u32, &Item)> = self
            .items
            .iter()
            .filter(|item| purpose.is_none_or(|p| item.purpose() == p))
            .filter_map(|item| {
                if words.is_empty() {
                    return Some((0, item));
                }
                let score = self.score(item, &words);
                (score > 0).then_some((score, item))
            })
            .collect();
        // Stable: equal scores keep path order.
        found.sort_by(|a, b| b.0.cmp(&a.0));
        found.into_iter().map(|(_, item)| item).collect()
    }

    /// How well an item matches: tags count most, then the file name, then
    /// the words of the description; every query word found adds.
    fn score(&self, item: &Item, words: &[String]) -> u32 {
        let name = item.file.to_lowercase();
        let (tags, text) = match &item.entry {
            Some(e) => (
                e.tags.iter().map(|t| t.to_lowercase()).collect::<Vec<_>>(),
                format!("{} {}", e.description, e.channels.clone().unwrap_or_default()).to_lowercase(),
            ),
            None => (Vec::new(), String::new()),
        };
        let pack = self.pack(&item.file).map(|p| p.name.to_lowercase()).unwrap_or_default();
        let text_words = query_words(&text);
        words
            .iter()
            .map(|w| {
                let mut score = 0;
                if tags.iter().any(|t| stem(t) == *w) {
                    score += 6;
                } else if tags.iter().any(|t| t.contains(w.as_str())) {
                    score += 3;
                }
                if name.contains(w.as_str()) {
                    score += 3;
                }
                if text_words.iter().any(|t| t == w) {
                    score += 2;
                } else if text.contains(w.as_str()) || pack.contains(w.as_str()) {
                    score += 1;
                }
                score
            })
            .sum()
    }

    /// Sets the catalog entry of a library file (adds one when it has none)
    /// and writes the catalog.
    pub fn describe(&mut self, entry: Entry) -> Result<(), String> {
        let file = entry.file.replace('\\', "/");
        if self.item(&file).is_none() {
            return Err(format!("{} is not a texture file of the library {}", file, self.dir.display()));
        }
        if let Some(problem) = &self.problem {
            return Err(format!("the catalog could not be read, fix it first: {}", problem));
        }
        let entry = Entry {
            file: file.clone(),
            tags: entry.tags.iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect(),
            description: entry.description.trim().to_string(),
            channels: entry.channels.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()),
            ..entry
        };
        match self.catalog.textures.iter_mut().find(|e| e.file == file) {
            Some(existing) => *existing = entry.clone(),
            None => {
                self.catalog.textures.push(entry.clone());
                self.catalog.textures.sort_by(|a, b| a.file.cmp(&b.file));
            }
        }
        if let Some(item) = self.items.iter_mut().find(|i| i.file == file) {
            item.entry = Some(entry);
        }
        self.save()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = self.dir.join(CATALOG_FILE);
        fs::write(&path, self.catalog.to_ron()).map_err(|e| format!("{}: {}", path.display(), e))
    }

    /// Header facts of a file (size and layout), when it can be read.
    pub fn info(&self, file: &str) -> Option<TextureInfo> {
        library::texture_info_at(&self.display_path(file), Path::new("")).ok()
    }
}

/// Lower-case words of a query; a plural `s` is dropped ("sparks" finds
/// "spark").
fn query_words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|w| !w.is_empty())
        .map(stem)
        .collect()
}

fn stem(word: &str) -> String {
    let word = word.to_lowercase();
    match word.strip_suffix('s') {
        Some(rest) if rest.len() >= 3 && !rest.ends_with('s') => rest.to_string(),
        _ => word,
    }
}

/// The catalog entry of a texture file inside some library folder (a folder
/// above it with a `library.ron` that lists it).
pub fn entry_for_file(file: &Path) -> Option<Entry> {
    let file = fs::canonicalize(file).ok()?;
    for dir in file.ancestors().skip(1) {
        let catalog = dir.join(CATALOG_FILE);
        if !catalog.is_file() {
            continue;
        }
        let relative = file.strip_prefix(dir).ok()?.to_string_lossy().replace('\\', "/");
        let catalog = Catalog::from_ron(&fs::read_to_string(&catalog).ok()?).ok()?;
        return catalog.textures.into_iter().find(|e| e.file == relative);
    }
    None
}

/// The purpose a texture gets when it is imported: its library entry's,
/// else guessed from the file name.
pub fn import_purpose(file: &Path) -> TexturePurpose {
    entry_for_file(file).map(|e| e.purpose).unwrap_or_else(|| {
        library::guess_purpose(&file.file_name().unwrap_or_default().to_string_lossy())
    })
}

/// Measured facts about a texture, in words, for describing it without
/// seeing it: layout, brightness, how much of it is visible, whether its
/// edges fade out (a sprite) or wrap without a seam (tileable), whether the
/// channels hold different pictures (channel-packed).
pub fn texture_facts(bytes: &[u8]) -> Result<String, String> {
    let info = library::texture_info(bytes)?;
    let image = library::decode(bytes)?.to_rgba8();
    let facts = Facts::measure(&image);
    let mut out = vec![info.describe()];
    out.push(if facts.grayscale { "grayscale".into() } else { "in colour".into() });
    if facts.packed {
        out.push(format!(
            "the channels hold different pictures (channel-packed?): mean R {:.0}%, G {:.0}%, B {:.0}%",
            facts.channel_mean[0] * 100.0,
            facts.channel_mean[1] * 100.0,
            facts.channel_mean[2] * 100.0
        ));
    }
    if facts.alpha_used {
        out.push(format!("transparent: {:.0}% of the area is covered (alpha)", facts.coverage * 100.0));
    } else {
        out.push("opaque".into());
    }
    out.push(format!("mean brightness {:.0}%", facts.brightness * 100.0));
    if facts.bright_share > 0.0 {
        out.push(format!("{:.0}% of the pixels are bright", facts.bright_share * 100.0));
    }
    if facts.edge_brightness < 0.03 {
        out.push("the edges are black/empty: a shape on a dark background (sprite)".into());
    } else if facts.seam <= 1.6 {
        out.push("the edges wrap without a seam (tileable)".into());
    } else {
        out.push("the edges do not wrap (a seam when tiled)".into());
    }
    Ok(out.join("; "))
}

/// What [`texture_facts`] measures.
struct Facts {
    grayscale: bool,
    packed: bool,
    channel_mean: [f32; 3],
    alpha_used: bool,
    /// Mean alpha.
    coverage: f32,
    /// Mean luminance × alpha.
    brightness: f32,
    /// Share of pixels brighter than half.
    bright_share: f32,
    /// Mean visible luminance on the border.
    edge_brightness: f32,
    /// Difference across the wrap-around edges relative to the difference
    /// between neighbouring pixels inside (about 1 = seamless).
    seam: f32,
}

impl Facts {
    fn measure(full: &RgbaImage) -> Self {
        let image = if full.width() > 256 || full.height() > 256 {
            image::imageops::thumbnail(full, full.width().min(256), full.height().min(256))
        } else {
            full.clone()
        };
        let n = (image.width() * image.height()).max(1) as f32;
        let lum = |p: &image::Rgba<u8>| (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0;
        let mut grayscale = true;
        let (mut coverage, mut brightness, mut bright, mut channel_diff) = (0.0, 0.0, 0.0, 0.0);
        let mut channel_mean = [0.0f32; 3];
        for p in image.pixels() {
            if (p[0] as i32 - p[1] as i32).abs() > 6 || (p[1] as i32 - p[2] as i32).abs() > 6 {
                grayscale = false;
            }
            let a = p[3] as f32 / 255.0;
            coverage += a;
            let l = lum(p) * a;
            brightness += l;
            if l > 0.5 {
                bright += 1.0;
            }
            for (c, mean) in channel_mean.iter_mut().enumerate() {
                *mean += p[c] as f32 / 255.0;
            }
            channel_diff += ((p[0] as f32 - p[1] as f32).abs() + (p[0] as f32 - p[2] as f32).abs()) / 510.0;
        }
        let (w, h) = image.dimensions();
        let mut edge = 0.0;
        for x in 0..w {
            for y in [0, h - 1] {
                let p = image.get_pixel(x, y);
                edge += lum(p) * p[3] as f32 / 255.0;
            }
        }
        // The seam, measured on the full image (thumbnails blur it away).
        let d = |a: &image::Rgba<u8>, b: &image::Rgba<u8>| (0..4).map(|c| (a[c] as f32 - b[c] as f32).abs()).sum::<f32>();
        let (fw, fh) = full.dimensions();
        let (mut across, mut inside) = (0.0, 0.0);
        if fw > 2 && fh > 2 {
            for y in 0..fh {
                across += d(full.get_pixel(0, y), full.get_pixel(fw - 1, y));
                inside += d(full.get_pixel(fw / 2, y), full.get_pixel(fw / 2 + 1, y));
            }
            for x in 0..fw {
                across += d(full.get_pixel(x, 0), full.get_pixel(x, fh - 1));
                inside += d(full.get_pixel(x, fh / 2), full.get_pixel(x, fh / 2 + 1));
            }
        }
        Facts {
            grayscale,
            packed: !grayscale && channel_diff / n > 0.08,
            channel_mean: channel_mean.map(|m| m / n),
            // A few not quite opaque pixels do not make a transparent texture.
            alpha_used: coverage / n < 0.99,
            coverage: coverage / n,
            brightness: brightness / n,
            bright_share: bright / n,
            edge_brightness: edge / (2 * w).max(1) as f32,
            seam: across / (inside + 1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset_library::tests::temp_dir;
    use image::{GrayImage, Luma};

    fn write_gray(path: &Path, f: impl Fn(u32, u32) -> u8) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        GrayImage::from_fn(64, 64, |x, y| Luma([f(x, y)])).save(path).unwrap();
    }

    fn sample_library(name: &str) -> PathBuf {
        let dir = temp_dir(name);
        write_gray(&dir.join("sparks/spark_a.png"), |x, y| if x > 20 && x < 40 && y > 20 && y < 40 { 255 } else { 0 });
        write_gray(&dir.join("noise/clouds.png"), |x, y| ((x * 4 + y * 2) % 256) as u8);
        write_gray(&dir.join("noise/undescribed_perlin.png"), |x, _| (x * 4) as u8);
        let catalog = Catalog {
            packs: vec![Pack { folder: "sparks".into(), name: "Spark pack".into(), license: "CC0".into(), ..default() }],
            textures: vec![
                Entry {
                    file: "sparks/spark_a.png".into(),
                    purpose: TexturePurpose::Sprite,
                    tags: vec!["spark".into(), "square".into()],
                    description: "A bright square spark on black.".into(),
                    ..default()
                },
                Entry {
                    file: "noise/clouds.png".into(),
                    purpose: TexturePurpose::Noise,
                    tileable: Some(true),
                    tags: vec!["clouds".into(), "smoke".into()],
                    description: "Soft clouds \"for\" smoke and fog.".into(),
                    channels: Some("R: clouds".into()),
                },
            ],
        };
        fs::write(dir.join(CATALOG_FILE), catalog.to_ron()).unwrap();
        dir
    }

    fn default<T: Default>() -> T {
        T::default()
    }

    #[test]
    fn the_catalog_round_trips() {
        let dir = sample_library("library_round_trip");
        let library = TextureLibrary::load(&dir);
        assert_eq!(library.problem, None);
        assert_eq!(library.catalog.textures.len(), 2);
        assert_eq!(library.catalog.textures[1].description, "Soft clouds \"for\" smoke and fog.");
        assert_eq!(Catalog::from_ron(&library.catalog.to_ron()).unwrap(), library.catalog);
    }

    #[test]
    fn files_are_listed_with_their_entries_and_packs() {
        let library = TextureLibrary::load(&sample_library("library_list"));
        let files: Vec<&str> = library.items.iter().map(|i| i.file.as_str()).collect();
        assert_eq!(files, ["noise/clouds.png", "noise/undescribed_perlin.png", "sparks/spark_a.png"]);
        assert!(library.item("noise/clouds.png").unwrap().described());
        let undescribed = library.item("noise/undescribed_perlin.png").unwrap();
        assert!(!undescribed.described());
        // Without an entry the purpose is guessed from the name.
        assert_eq!(undescribed.purpose(), TexturePurpose::Noise);
        assert_eq!(library.pack("sparks/spark_a.png").unwrap().name, "Spark pack");
        assert!(library.pack("sparksx/a.png").is_none());
    }

    #[test]
    fn search_ranks_tags_names_and_descriptions() {
        let library = TextureLibrary::load(&sample_library("library_search"));
        let files = |q: &str, p: Option<TexturePurpose>| -> Vec<String> {
            library.search(q, p).iter().map(|i| i.file.clone()).collect()
        };
        // Plural words find the singular tag.
        assert_eq!(files("sparks", None), ["sparks/spark_a.png"]);
        assert_eq!(files("fog", None), ["noise/clouds.png"]);
        assert_eq!(files("smoke perlin", None)[0], "noise/clouds.png");
        assert_eq!(files("", Some(TexturePurpose::Noise)).len(), 2);
        assert!(files("lightning", None).is_empty());
    }

    #[test]
    fn describing_adds_or_replaces_an_entry_and_saves() {
        let dir = sample_library("library_describe");
        let mut library = TextureLibrary::load(&dir);
        let entry = Entry {
            file: "noise/undescribed_perlin.png".into(),
            purpose: TexturePurpose::Noise,
            tags: vec![" Gradient ".into(), "".into()],
            description: " A left-to-right ramp. ".into(),
            ..default()
        };
        library.describe(entry).unwrap();
        let reloaded = TextureLibrary::load(&dir);
        let item = reloaded.item("noise/undescribed_perlin.png").unwrap();
        let entry = item.entry.as_ref().unwrap();
        assert_eq!(entry.tags, ["gradient"]);
        assert_eq!(entry.description, "A left-to-right ramp.");
        assert!(library.describe(Entry { file: "missing.png".into(), ..default() }).is_err());
    }

    #[test]
    fn imports_take_the_purpose_of_the_library_entry() {
        let dir = sample_library("library_purpose");
        // "clouds" would be guessed as a sprite; the entry says Noise.
        assert_eq!(import_purpose(&dir.join("noise/clouds.png")), TexturePurpose::Noise);
        assert_eq!(import_purpose(&dir.join("sparks/spark_a.png")), TexturePurpose::Sprite);
        assert_eq!(import_purpose(&dir.join("noise/undescribed_perlin.png")), TexturePurpose::Noise);
    }

    #[test]
    fn facts_tell_sprites_from_tileable_noise() {
        let dir = sample_library("library_facts");
        let sprite = texture_facts(&fs::read(dir.join("sparks/spark_a.png")).unwrap()).unwrap();
        assert!(sprite.contains("grayscale"), "{}", sprite);
        assert!(sprite.contains("sprite"), "{}", sprite);
        let tile = dir.join("tile.png");
        write_gray(&tile, |x, y| (128.0 + 100.0 * ((x as f32 / 64.0 * std::f32::consts::TAU).sin() * (y as f32 / 64.0 * std::f32::consts::TAU).cos())) as u8);
        let tile = texture_facts(&fs::read(tile).unwrap()).unwrap();
        assert!(tile.contains("tileable"), "{}", tile);
    }
}

//! MCP tools of the texture library (`crate::texture_library`):
//! `search_textures`, `inspect_texture` and `describe_library_texture`.
//! Agents cannot see images; these give them the catalog's words and
//! measured facts instead.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use omagari::format::TexturePurpose;
use serde_json::Value;

use super::{parse_purpose, Context};
use crate::asset_library as library;
use crate::texture_library::{self, Entry, Item, TextureLibrary};

/// Matches listed when the call gives no `limit`.
const DEFAULT_LIMIT: usize = 25;
/// Undescribed files measured in one call (each is decoded).
const MAX_MEASURED: usize = 20;

pub fn search_textures(args: &Value, ctx: &Context) -> Result<String, String> {
    let query = args.get("query").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let purpose = args.get("purpose").and_then(Value::as_str).map(parse_purpose).transpose()?;
    let limit = args.get("limit").and_then(Value::as_u64).map(|n| n.clamp(1, 500) as usize).unwrap_or(DEFAULT_LIMIT);
    let undescribed = args.get("undescribed").and_then(Value::as_bool).unwrap_or(false);
    let library = TextureLibrary::load(&ctx.library_dir);

    let described = library.items.iter().filter(|i| i.described()).count();
    let mut out = format!(
        "Texture library {} ({} textures, {} described).\n",
        library.dir.display(),
        library.items.len(),
        described
    );
    if let Some(problem) = &library.problem {
        out += &format!("WARNING: the catalog could not be read: {}\n", problem);
    }
    if library.items.is_empty() {
        out += &format!(
            "It is empty. Put texture files into {} (subfolders per pack) and describe them with describe_library_texture.\n",
            library.dir.display()
        );
        return Ok(out);
    }

    if undescribed {
        let items: Vec<&Item> = library.items.iter().filter(|i| !i.described()).collect();
        out += &format!("\nNot described ({}); measured facts of the first {}:\n", items.len(), items.len().min(MAX_MEASURED));
        for item in items.iter().take(MAX_MEASURED) {
            let facts = fs::read(library.path_of(&item.file))
                .map_err(|e| e.to_string())
                .and_then(|b| texture_library::texture_facts(&b))
                .unwrap_or_else(|e| format!("not readable: {}", e));
            out += &format!("- {} — {}\n", library.display_path(&item.file), facts);
        }
        out += "Describe them with describe_library_texture(path, description, tags, purpose).\n";
        return Ok(out);
    }

    if query.is_empty() && purpose.is_none() {
        out += &overview(&library);
        return Ok(out);
    }

    let found = library.search(&query, purpose);
    out += "Add one to a project with import_asset(path: \"<path>\", project: \"<name>\"): it is copied into the game assets folder with the purpose shown.\n";
    let what = match (query.is_empty(), purpose) {
        (false, Some(p)) => format!("\"{}\" ({})", query, p.name()),
        (false, None) => format!("\"{}\"", query),
        (true, Some(p)) => p.name().to_string(),
        (true, None) => String::new(),
    };
    if found.is_empty() {
        out += &format!("\nNothing matches {}. Try other words (shapes: ring, streak, puff; uses: smoke, fire, shield) or call without a query for the tags.\n", what);
        return Ok(out);
    }
    out += &format!("\nMatches for {} ({}, best first{}):\n", what, found.len(), if found.len() > limit { format!(", showing {}", limit) } else { String::new() });
    let mut packs_used: Vec<&str> = Vec::new();
    for item in found.iter().take(limit) {
        out += &item_line(&library, item);
        if let Some(pack) = library.pack(&item.file) {
            if !packs_used.contains(&pack.folder.as_str()) {
                packs_used.push(&pack.folder);
            }
        }
    }
    if !packs_used.is_empty() {
        out += "\nPacks of these textures:\n";
        for folder in packs_used {
            if let Some(pack) = library.catalog.packs.iter().find(|p| p.folder == folder) {
                out += &format!("- {}/ {} — license: {}. {}\n", pack.folder, pack.name, pack.license, pack.notes);
            }
        }
    }
    Ok(out)
}

/// One search result: path, purpose, layout, tileable, tags, description,
/// channels.
fn item_line(library: &TextureLibrary, item: &Item) -> String {
    let layout = library.info(&item.file).map(|i| i.describe()).unwrap_or_else(|| "not inspected".into());
    let mut facts = vec![item.purpose().name().to_string(), layout];
    match item.entry.as_ref().and_then(|e| e.tileable) {
        Some(true) => facts.push("tileable".into()),
        Some(false) => facts.push("seam when tiled".into()),
        None => {}
    }
    let mut line = format!("- {} [{}]", library.display_path(&item.file), facts.join(", "));
    match &item.entry {
        Some(entry) if !entry.description.is_empty() => {
            if !entry.tags.is_empty() {
                line += &format!(" tags: {}", entry.tags.join(", "));
            }
            line += &format!(" — {}", entry.description);
            if let Some(channels) = &entry.channels {
                line += &format!(" Channels: {}.", channels);
            }
        }
        _ => line += " — not described (inspect_texture measures it)",
    }
    line + "\n"
}

/// Without a query: the packs, how many textures of each purpose, and the
/// common tags to search for.
fn overview(library: &TextureLibrary) -> String {
    let mut out = String::from(
        "Search with search_textures(query: \"words\", purpose?) — words are matched against tags, file names and descriptions.\n\nPacks:\n",
    );
    let mut folders: BTreeMap<String, Vec<&Item>> = BTreeMap::new();
    for item in library.items.iter() {
        let folder = library.pack(&item.file).map(|p| p.folder.clone()).unwrap_or_else(|| {
            item.file.split('/').next().filter(|_| item.file.contains('/')).unwrap_or("(top level)").to_string()
        });
        folders.entry(folder).or_default().push(item);
    }
    for (folder, items) in folders.iter() {
        let pack = library.catalog.packs.iter().find(|p| &p.folder == folder);
        let mut purposes: BTreeMap<&str, usize> = BTreeMap::new();
        let mut tags: BTreeMap<&str, usize> = BTreeMap::new();
        for item in items {
            *purposes.entry(item.purpose().name()).or_default() += 1;
            for tag in item.entry.iter().flat_map(|e| e.tags.iter()) {
                *tags.entry(tag.as_str()).or_default() += 1;
            }
        }
        let mut tags: Vec<(&str, usize)> = tags.into_iter().collect();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let purposes: Vec<String> = purposes.iter().map(|(p, n)| format!("{} {}", n, p)).collect();
        out += &format!("- {}/ ({} textures: {})", folder, items.len(), purposes.join(", "));
        if let Some(pack) = pack {
            out += &format!(" {} — license: {}. {}", pack.name, pack.license, pack.notes);
        }
        if !tags.is_empty() {
            let common: Vec<&str> = tags.iter().take(30).map(|(t, _)| *t).collect();
            out += &format!("\n  common tags: {}", common.join(", "));
        }
        out += "\n";
    }
    let undescribed = library.items.iter().filter(|i| !i.described()).count();
    if undescribed > 0 {
        out += &format!("\n{} textures are not described: search_textures(undescribed: true) lists them with measured facts.\n", undescribed);
    }
    out
}

/// The bytes of a texture named by a library path, a game assets path, a
/// built-in path or any file path, and what it is.
fn texture_source(path: &str, library: &TextureLibrary, ctx: &Context) -> Result<(Vec<u8>, String, Option<String>), String> {
    if let Some(item) = library.resolve(path) {
        let bytes = fs::read(library.path_of(&item.file)).map_err(|e| e.to_string())?;
        return Ok((bytes, format!("library texture {}", library.display_path(&item.file)), Some(item.file.clone())));
    }
    let root = ctx.assets_root();
    if library::is_builtin(path) || (!Path::new(path).is_absolute() && root.join(path).is_file()) {
        return Ok((library::texture_bytes(path, &root)?, format!("game texture {}", path), None));
    }
    let bytes = fs::read(path).map_err(|e| format!("{}: {} (not a library, game assets or built-in texture either)", path, e))?;
    Ok((bytes, format!("file {}", path), None))
}

pub fn inspect_texture(args: &Value, ctx: &Context) -> Result<String, String> {
    let path = args.get("path").and_then(Value::as_str).ok_or("missing `path`")?;
    let library = TextureLibrary::load(&ctx.library_dir);
    let (bytes, what, library_file) = texture_source(path, &library, ctx)?;
    let facts = if library::is_converted_texture_file(Path::new(path)) {
        "a TGA file: import_asset converts it to PNG; measure the PNG it writes".to_string()
    } else {
        texture_library::texture_facts(&bytes)?
    };
    let mut out = format!("{}: {}.\n", what, facts);
    if let Some(file) = library_file {
        match library.item(&file).and_then(|i| i.entry.as_ref()) {
            Some(entry) => {
                out += &format!("Catalog: purpose {}, tags [{}]: {}", entry.purpose.name(), entry.tags.join(", "), entry.description);
                if let Some(channels) = &entry.channels {
                    out += &format!(" Channels: {}.", channels);
                }
                out += "\n";
            }
            None => out += "Not described in the catalog yet: describe_library_texture(path, description, tags, purpose).\n",
        }
        if let Some(pack) = library.pack(&file) {
            out += &format!("Pack: {} — license: {}. {}\n", pack.name, pack.license, pack.notes);
        }
    }
    Ok(out)
}

/// Tags from a JSON array of strings or one comma-separated string.
fn tags_arg(value: &Value) -> Result<Vec<String>, String> {
    match value {
        Value::Array(items) => items
            .iter()
            .map(|t| t.as_str().map(str::to_string).ok_or_else(|| "`tags` must be strings".to_string()))
            .collect(),
        Value::String(text) => Ok(text.split(',').map(str::to_string).collect()),
        _ => Err("`tags` must be a list of words or a comma-separated string".into()),
    }
}

pub fn describe_library_texture(args: &Value, ctx: &Context) -> Result<String, String> {
    let path = args.get("path").and_then(Value::as_str).ok_or("missing `path`")?;
    let mut library = TextureLibrary::load(&ctx.library_dir);
    let item = library
        .resolve(path)
        .ok_or_else(|| format!("{} is not a texture file of the library {}", path, library.dir.display()))?
        .clone();
    // Fields the call leaves out keep their current value.
    let mut entry = item.entry.clone().unwrap_or_else(|| Entry {
        file: item.file.clone(),
        purpose: item.purpose(),
        ..Entry::default()
    });
    if let Some(description) = args.get("description").and_then(Value::as_str) {
        entry.description = description.to_string();
    }
    if let Some(tags) = args.get("tags") {
        entry.tags = tags_arg(tags)?;
    }
    if let Some(purpose) = args.get("purpose").and_then(Value::as_str) {
        entry.purpose = parse_purpose(purpose)?;
    }
    if let Some(tileable) = args.get("tileable") {
        entry.tileable = tileable.as_bool();
    }
    if let Some(channels) = args.get("channels").and_then(Value::as_str) {
        entry.channels = Some(channels.to_string());
    }
    if entry.description.trim().is_empty() {
        return Err("give a `description`: what the texture looks like and what it is good for".into());
    }
    if entry.purpose == TexturePurpose::Sprite && entry.tileable.is_some() {
        entry.tileable = None;
    }
    library.describe(entry.clone())?;
    Ok(format!(
        "Saved the catalog entry of {} in {}: purpose {}, tags [{}]: {}",
        library.display_path(&entry.file),
        library.dir.join(texture_library::CATALOG_FILE).display(),
        entry.purpose.name(),
        entry.tags.iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(", "),
        entry.description.trim()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset_library::tests::{temp_dir, write_test_png};
    use crate::settings::GameAssets;
    use crate::texture_library::{Catalog, Pack};
    use serde_json::json;

    /// A library with a described sprite and an undescribed file, and an
    /// empty game assets folder.
    fn setup(name: &str) -> (std::path::PathBuf, Context) {
        let dir = temp_dir(name);
        let library = dir.join("library");
        write_test_png(&library.join("pack/ring_glow.png"));
        write_test_png(&library.join("pack/new_download.png"));
        let catalog = Catalog {
            packs: vec![Pack { folder: "pack".into(), name: "Test pack".into(), license: "CC0".into(), ..Pack::default() }],
            textures: vec![Entry {
                file: "pack/ring_glow.png".into(),
                tags: vec!["ring".into(), "shockwave".into()],
                description: "Thin bright ring: shockwaves.".into(),
                ..Entry::default()
            }],
        };
        fs::write(library.join(texture_library::CATALOG_FILE), catalog.to_ron()).unwrap();
        fs::create_dir_all(dir.join("game")).unwrap();
        let game = GameAssets::resolve(Some(dir.join("game").to_string_lossy().to_string()), None, &Default::default());
        (dir.clone(), Context::new(game).with_library(&library))
    }

    #[test]
    fn search_lists_matches_with_paths_and_packs() {
        let (dir, ctx) = setup("mcp_search_textures");
        let out = search_textures(&json!({ "query": "shockwaves" }), &ctx).unwrap();
        assert!(out.contains("pack/ring_glow.png [Sprite, 4×2 PNG"), "{}", out);
        assert!(out.contains("Thin bright ring"), "{}", out);
        assert!(out.contains("Test pack — license: CC0"), "{}", out);
        assert!(!out.contains("new_download"), "{}", out);
        let overview = search_textures(&json!({}), &ctx).unwrap();
        assert!(overview.contains("pack/ (2 textures: 2 Sprite)"), "{}", overview);
        assert!(overview.contains("1 textures are not described"), "{}", overview);
        let undescribed = search_textures(&json!({ "undescribed": true }), &ctx).unwrap();
        assert!(undescribed.contains("new_download.png — 4×2 PNG"), "{}", undescribed);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn describe_writes_the_catalog_and_import_uses_its_purpose() {
        let (dir, ctx) = setup("mcp_describe_texture");
        let out = describe_library_texture(
            &json!({ "path": "pack/new_download.png", "description": "Soft clouds.", "tags": "clouds, smoke", "purpose": "Noise", "tileable": true }),
            &ctx,
        )
        .unwrap();
        assert!(out.contains("purpose Noise, tags [clouds, smoke]"), "{}", out);
        let library = TextureLibrary::load(&ctx.library_dir);
        let entry = library.item("pack/new_download.png").unwrap().entry.clone().unwrap();
        assert_eq!((entry.purpose, entry.tileable), (TexturePurpose::Noise, Some(true)));
        // Fields left out keep their value.
        describe_library_texture(&json!({ "path": "pack/new_download.png", "description": "Soft clouds, tiling." }), &ctx).unwrap();
        let library = TextureLibrary::load(&ctx.library_dir);
        assert_eq!(library.item("pack/new_download.png").unwrap().entry.as_ref().unwrap().tags, ["clouds", "smoke"]);
        assert!(describe_library_texture(&json!({ "path": "pack/ring_glow.png", "description": " " }), &ctx).is_err());

        // import_asset of the library file: "new_download" alone would be a Sprite.
        let imported = super::super::call_tool("import_asset", &json!({ "path": library.display_path("pack/new_download.png") }), &ctx).unwrap();
        assert!(imported.contains("purpose:Noise"), "{}", imported);
        assert!(imported.contains("Library texture: Soft clouds, tiling."), "{}", imported);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inspect_measures_library_and_game_textures() {
        let (dir, ctx) = setup("mcp_inspect_texture");
        let out = inspect_texture(&json!({ "path": "pack/ring_glow.png" }), &ctx).unwrap();
        assert!(out.starts_with("library texture"), "{}", out);
        assert!(out.contains("in colour"), "{}", out);
        assert!(out.contains("Catalog: purpose Sprite, tags [ring, shockwave]"), "{}", out);
        let out = inspect_texture(&json!({ "path": "omagari://textures/glow1.png" }), &ctx).unwrap();
        assert!(out.starts_with("game texture omagari://textures/glow1.png"), "{}", out);
        assert!(out.contains("grayscale"), "{}", out);
        assert!(inspect_texture(&json!({ "path": "nothing.png" }), &ctx).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}

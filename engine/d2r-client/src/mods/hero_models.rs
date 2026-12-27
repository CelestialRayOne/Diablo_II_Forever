//! The other models of heroes: which one the own hero has, kept in a small file beside his save (a realm keeps it in
//! the save it holds, and the file here is only a memory of it), and which ones the
//! other players of the game have, over the mod channel of the `hero-models` package.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use d2_mod::hero_models::{WORN_AS, installed, valid_id};
use d2_mod::net::builtin_wire::hero_models::{decode_wears, decode_yours, encode_choice, encode_wish};
use d2_mod::{HookFlow, LifecycleWorldEnter, LifecycleWorldLeave, ModContext, ModNetSender, ModNetTarget, ModPlugin, ModResult, Phase, PluginMetadata};

use d2r_ui::assets::{Sheet, SheetRef};

use super::package::PackageId;

/// The file beside a save. Not `with_extension`: a name may hold a dot.
fn beside(save: &Path) -> PathBuf {
    let mut name = save.as_os_str().to_owned();
    name.push(".model");
    name.into()
}

/// Built-in plugin name shared with the server side of the package.
pub const MOD_ID: &str = d2_mod::hero_models::BUILTIN;
/// Players remembered in one game.
const PLAYERS_MAX: usize = 256;

#[derive(Default)]
struct State {
    /// The save of the hero in the game, and his model.
    save: Option<PathBuf>,
    own: Option<String>,
    /// The server holds the save.
    on_realm: bool,
    others: BTreeMap<u32, String>,
    /// One for each mod with models: each has its channel.
    senders: Vec<Arc<dyn ModNetSender>>,
}

static STATE: Mutex<State> = Mutex::new(State { save: None, own: None, on_realm: false, others: BTreeMap::new(), senders: Vec::new() });

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

impl State {
    fn send(sender: &dyn ModNetSender, frame: &[u8]) {
        let Some(channel) = sender.channel_for_mod(MOD_ID) else { return };
        if let Err(why) = sender.send_mod_message(ModNetTarget::Server, channel, frame) {
            eprintln!("hero models: the own model was not sent: {why}");
        }
    }

    /// What the server hears as the hero enters the game.
    fn greeting(&self) -> Vec<u8> {
        if self.on_realm { encode_wish(self.own.as_deref()) } else { encode_choice(self.own.as_deref()) }
    }

    fn change(&mut self, model: Option<String>) {
        self.own = model;
        if let Some(save) = &self.save {
            keep(save, self.own.as_deref());
        }
    }

    fn heard(&mut self, frame: &[u8]) {
        if let Some(model) = decode_yours(frame).filter(|_| self.on_realm) {
            if model != self.own {
                self.change(model);
            }
            return;
        }
        match decode_wears(frame) {
            Some((unit, Some(model))) if self.others.len() < PLAYERS_MAX || self.others.contains_key(&unit) => {
                self.others.insert(unit, model);
            }
            Some((unit, None)) => drop(self.others.remove(&unit)),
            _ => {}
        }
    }
}

/// The model kept beside `save`.
pub fn kept(save: &Path) -> Option<String> {
    let text = std::fs::read_to_string(beside(save)).ok()?;
    Some(text.trim()).filter(|id| valid_id(id)).map(str::to_owned)
}

/// Keeps a hero's model beside his save. The class's own model needs no file.
pub fn keep(save: &Path, model: Option<&str>) {
    let file = beside(save);
    let done = match model {
        Some(id) => file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&file, id)),
        None => std::fs::remove_file(&file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
    };
    if let Err(e) = done {
        crate::notices::tell(crate::notices::Level::Warning, format!("The hero's model was not kept in {}: {e}", file.display()));
    }
}

/// Where this client remembers the model of a hero on a realm, for the character screen and for a new hero.
pub fn realm_hero(realm: &str, account: &str, hero: &str) -> Option<PathBuf> {
    let key = crate::ui::char_bindings::CharacterKey::new(realm, account, hero)?;
    Some(d2r_ui::options::store::file::settings_dir()?.join("hero_models").join(key.file_name()))
}

/// The hero in `save` goes into a game.
pub fn plays(save: &Path) {
    enters(save, false);
}

/// A hero of a realm goes into a game.
pub fn plays_on_realm(realm: &str, account: &str, hero: &str) {
    if let Some(memory) = realm_hero(realm, account, hero) {
        enters(&memory, true);
    }
}

fn enters(save: &Path, on_realm: bool) {
    let mut state = state();
    state.on_realm = on_realm;
    state.own = kept(save);
    state.save = Some(save.to_owned());
    #[cfg(d2r_world_host)]
    d2r_render::world_host::client::set_other_model(state.own.as_deref().is_some_and(|id| installed().iter().any(|m| m.id == id)));
}

/// `(id, name)` of the models that fit a class.
pub fn fitting(class: &str) -> Vec<(String, String)> {
    installed().iter().filter(|m| m.fits(class)).map(|m| (m.id.clone(), m.name.clone())).collect()
}

/// Adds a hero's model to what he wears, for the drawing.
pub fn dress(worn: &mut Vec<(String, String)>, model: Option<String>) {
    worn.extend(model.map(|id| (id, WORN_AS.to_owned())));
}

/// The model of another player's unit.
pub fn of_unit(unit: u32) -> Option<String> {
    state().others.get(&unit).cloned()
}

pub fn own() -> Option<String> {
    state().own.clone()
}

/// `/model <id>` or `/model off` in a game: changes the own hero's model and keeps it. Without a word it lists them.
pub fn command(words: &str) -> String {
    let models = installed();
    let wanted = words.trim().to_ascii_lowercase();
    if wanted.is_empty() {
        let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
        return if ids.is_empty() { "No hero models are installed.".into() } else { format!("Hero models: {}. /model off for your own.", ids.join(", ")) };
    }
    let model = match wanted.as_str() {
        "off" => None,
        id => match models.iter().find(|m| m.id == id) {
            Some(model) => Some(model),
            None => return format!("There is no hero model {id}."),
        },
    };
    let mut state = state();
    state.change(model.map(|m| m.id.clone()));
    let choice = encode_choice(state.own.as_deref());
    state.senders.iter().for_each(|sender| State::send(&**sender, &choice));
    match model {
        Some(m) => format!("Your hero looks like {} now. A Sorceress changes in the next game.", m.name),
        None => "Your hero has the look of the class again.".into(),
    }
}

/// A picture of a model as the form for a new hero shows it.
struct Picture {
    id: String,
    /// `None` for a package without a usable one.
    sheet: Option<SheetRef>,
    drawn: bool,
}

static PICTURES: Mutex<Vec<Picture>> = Mutex::new(Vec::new());
/// Larger pictures are made smaller, so one takes a megabyte at most.
const PICTURE_SIDE: u32 = 512;

/// The picture in the package of a model, for this frame. Whoever presents the frame frees it with [`unused_pictures`].
pub fn picture(id: &str) -> Option<SheetRef> {
    let mut pictures = PICTURES.lock().unwrap_or_else(PoisonError::into_inner);
    let at = pictures.iter().position(|p| p.id == id).unwrap_or_else(|| {
        let model = installed().iter().find(|m| m.id == id).cloned();
        let sheet = model.and_then(|m| match read_picture(&m.dir.join(d2_mod::hero_models::PICTURE)) {
            Ok(sheet) => sheet.map(Arc::new),
            Err(why) => {
                eprintln!("hero models: the picture of {id}: {why}");
                None
            }
        });
        pictures.push(Picture { id: id.to_owned(), sheet, drawn: true });
        pictures.len() - 1
    });
    pictures[at].drawn = true;
    pictures[at].sheet.clone()
}

/// The pictures the last frame did not draw, which leave the memory with the caller.
pub fn unused_pictures() -> Vec<SheetRef> {
    let mut pictures = PICTURES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut unused = Vec::new();
    pictures.retain_mut(|p| {
        let drawn = std::mem::take(&mut p.drawn);
        if !drawn {
            unused.extend(p.sheet.take());
        }
        drawn
    });
    unused
}

#[cfg(not(feature = "world"))]
fn read_picture(_: &Path) -> Result<Option<Sheet>, String> {
    Ok(None)
}

/// `None` without a file.
#[cfg(feature = "world")]
fn read_picture(file: &Path) -> Result<Option<Sheet>, String> {
    const SIDE_MAX: u32 = 4096;
    let Ok(file) = std::fs::File::open(file) else { return Ok(None) };
    let mut decoder = png::Decoder::new_with_limits(std::io::BufReader::new(file), png::Limits { bytes: 64 << 20 });
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let (w, h) = (reader.info().width, reader.info().height);
    if w > SIDE_MAX || h > SIDE_MAX {
        return Err(format!("{w} x {h} is more than {SIDE_MAX} on a side"));
    }
    let mut pixels = vec![0; reader.output_buffer_size().ok_or("it is too large")?];
    let info = reader.next_frame(&mut pixels).map_err(|e| e.to_string())?;
    // Gray with alpha has two bytes, colour with alpha four.
    let size = info.color_type.samples();
    let step = w.max(h).div_ceil(PICTURE_SIDE);
    let (out_w, out_h) = (w.div_ceil(step), h.div_ceil(step));
    let mut rgba = Vec::with_capacity((out_w * out_h * 4) as usize);
    for (y, x) in (0..out_h).flat_map(|y| (0..out_w).map(move |x| (y * step, x * step))) {
        let (mut sum, mut n) = ([0u32; 4], 0);
        for (y, x) in (y..h.min(y + step)).flat_map(|y| (x..w.min(x + step)).map(move |x| (y, x))) {
            let at = (y as usize * w as usize + x as usize) * size;
            let p = &pixels[at..at + size];
            let p = if size == 2 { [p[0], p[0], p[0], p[1]] } else { [p[0], p[1], p[2], p[3]] };
            sum.iter_mut().zip(p).for_each(|(sum, p)| *sum += u32::from(p));
            n += 1;
        }
        rgba.extend(sum.map(|sum| (sum / n) as u8));
    }
    Ok(Some(Sheet { name: "hero model".into(), frame_w: out_w, h: out_h, frames: 1, stride: out_w, strip_w: out_w, rgba, frame_rects: Vec::new() }))
}

struct HeroModels {
    package: PackageId,
}

pub fn plugin() -> Box<dyn ModPlugin> {
    Box::new(HeroModels { package: PackageId::default() })
}

impl ModPlugin for HeroModels {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata::new(MOD_ID, MOD_ID, "1.0.0")
    }

    fn on_enable(&mut self, ctx: &mut ModContext) -> ModResult<()> {
        self.package.bind(ctx);
        let sender = ctx.net_sender().map(|sender| self.package.sender(MOD_ID, sender));
        ctx.register_hook::<LifecycleWorldEnter, _>(Phase::After, 0, move |_| {
            let mut state = state();
            if let Some(sender) = &sender {
                State::send(&**sender, &state.greeting());
                state.senders.push(Arc::clone(sender));
            }
            HookFlow::Continue
        });
        ctx.register_hook::<LifecycleWorldLeave, _>(Phase::After, 0, |_| {
            let mut state = state();
            state.senders.clear();
            state.others.clear();
            HookFlow::Continue
        });
        Ok(())
    }

    fn on_disable(&mut self, _ctx: &mut ModContext) -> ModResult<()> {
        self.package.unbind();
        let mut state = state();
        state.senders.clear();
        state.others.clear();
        Ok(())
    }

    fn on_net_message(&mut self, _ctx: &mut ModContext, _sender: u32, _channel: u16, frame: &[u8]) -> ModResult<()> {
        state().heard(frame);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2_mod::net::builtin_wire::hero_models::{encode_wears, encode_yours};

    #[test]
    fn a_model_is_kept_beside_the_save_and_goes_with_it() {
        let dir = std::env::temp_dir().join(format!("hero-model-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("Hero.d2s");
        assert_eq!(kept(&save), None);
        keep(&save, Some("knight"));
        assert_eq!(kept(&save).as_deref(), Some("knight"));
        std::fs::write(beside(&save), "../up").unwrap();
        assert_eq!(kept(&save), None);
        keep(&save, None);
        keep(&save, None);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn the_realm_keeps_the_model_and_this_client_remembers_it() {
        let dir = std::env::temp_dir().join(format!("hero-model-realm-{}", std::process::id()));
        let memory = dir.join("new").join("hero.json");
        keep(&memory, Some("knight"));
        let mut state = State { save: Some(memory.clone()), own: kept(&memory), on_realm: true, ..State::default() };
        assert_eq!(state.greeting(), encode_wish(Some("knight")), "a save the realm holds goes first");
        state.heard(&encode_yours(Some("thief")));
        assert_eq!((state.own.as_deref(), kept(&memory).as_deref()), (Some("thief"), Some("thief")));
        state.heard(&encode_yours(None));
        assert_eq!((state.own.as_deref(), kept(&memory)), (None, None));
        // The own save is the truth in a game of one's own.
        state = State { own: Some("knight".into()), ..State::default() };
        assert_eq!(state.greeting(), encode_choice(Some("knight")));
        state.heard(&encode_yours(None));
        assert_eq!(state.own.as_deref(), Some("knight"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(feature = "world")]
    #[test]
    fn a_picture_is_made_small_and_leaves_with_the_form() {
        let dir = std::env::temp_dir().join(format!("hero-model-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(d2_mod::hero_models::PICTURE);
        assert!(read_picture(&file).unwrap().is_none());
        for (color, pixel) in [(png::ColorType::Rgba, &[200, 100, 50, 255][..]), (png::ColorType::Rgb, &[200, 100, 50]), (png::ColorType::Grayscale, &[200])] {
            let (w, h) = (1200u32, 1500u32);
            let mut encoder = png::Encoder::new(std::fs::File::create(&file).unwrap(), w, h);
            encoder.set_color(color);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&pixel.repeat((w * h) as usize)).unwrap();
            writer.finish().unwrap();
            let sheet = read_picture(&file).unwrap().unwrap();
            assert_eq!((sheet.frame_w, sheet.h, sheet.rgba.len()), (400, 500, 400 * 500 * 4));
            let first = if color == png::ColorType::Grayscale { [200, 200, 200, 255] } else { [200, 100, 50, 255] };
            assert_eq!(sheet.rgba[..4], first);
        }
        std::fs::write(&file, b"no picture").unwrap();
        assert!(read_picture(&file).is_err());
        std::fs::write(&file, []).unwrap();
        assert!(read_picture(&file).is_err());

        let sheet = Arc::new(Sheet { name: String::new(), frame_w: 1, h: 1, frames: 1, stride: 1, strip_w: 1, rgba: vec![0; 4], frame_rects: Vec::new() });
        PICTURES.lock().unwrap().push(Picture { id: "p".into(), sheet: Some(Arc::clone(&sheet)), drawn: false });
        assert!(picture("p").is_some());
        assert!(unused_pictures().is_empty(), "the frame drew it");
        assert_eq!(unused_pictures().len(), 1);
        assert_eq!(Arc::strong_count(&sheet), 1, "nothing of it stays");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_server_tells_who_wears_what() {
        let mut state = State::default();
        state.heard(&encode_wears(7, Some("knight")));
        state.heard(&encode_wears(8, Some("thief")));
        state.heard(&encode_wears(8, None));
        state.heard(b"\x02junk");
        assert_eq!(state.others, [(7, "knight".to_owned())].into());
        for unit in 0..1000 {
            state.heard(&encode_wears(unit, Some("knight")));
        }
        assert_eq!(state.others.len(), PLAYERS_MAX);
    }

    /// A hero with another model, made here out of the installed game's own files: only the light armour, and a head
    /// of its own under the package's folder.
    #[cfg(d2r_world_host)]
    #[test]
    #[ignore = "mounts files for the whole process; run it alone, with the installed game"]
    fn another_model_loads_and_a_missing_one_leaves_the_own() {
        use d2_mod::hero_models as installed_models;
        use d2r_render::world_host::others::prepare;

        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let root = std::env::var_os("D2R_ROOT").map_or_else(|| ".".into(), PathBuf::from);
        let files = d2r_assets::gamefiles::active().unwrap();
        let mod_dir = std::env::temp_dir().join(format!("hero-model-installed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&mod_dir);
        let home = "data/hd/character/custom/test_knight";
        let package = mod_dir.join("models/knight");
        std::fs::create_dir_all(package.join(home)).unwrap();
        let mut unit: serde_json::Value = serde_json::from_slice(&files.read("data/hd/character/player/paladin.json").unwrap()).unwrap();
        let parts = unit["entities"].as_array_mut().unwrap();
        parts.retain(|p| !p["name"].as_str().is_some_and(|n| n.ends_with("_med") || n.ends_with("_hvy")));
        let mut components = parts.iter_mut().flat_map(|p| p["components"].as_array_mut().unwrap());
        let head = components.find(|c| c["filename"].as_str().is_some_and(|f| f.ends_with("/head.model"))).unwrap();
        let from = head["filename"].as_str().unwrap().to_owned();
        let to = format!("{home}/face.model");
        head["filename"] = to.as_str().into();
        for lod in 0..5 {
            let level = |path: &str| path.replace(".model", &format!("_lod{lod}.model"));
            if let Ok(bytes) = files.read(&level(&from)) {
                std::fs::write(package.join(level(&to)), bytes).unwrap();
            }
        }
        std::fs::write(package.join(home).join("paladin.json"), serde_json::to_vec(&unit).unwrap()).unwrap();
        let description = format!(
            r#"{{"format":1,"id":"test_knight","playable":true,"classes":{{"paladin":{{"unit":"{home}/paladin.json"}}}},"equipment":{{"hide":["shield"]}}}}"#
        );
        std::fs::write(package.join("d2rlm.json"), description).unwrap();

        let (models, problems) = installed_models::read_packages([mod_dir.as_path()]);
        assert!(models.len() == 1 && problems.is_empty(), "{problems:?}");
        installed_models::install(models);
        let mut manifest = d2_mod::ModManifest::parse_toml("id = 'm'\nname = 'M'").unwrap();
        manifest.asset_overlays = installed_models::overlays(&mod_dir);
        files.mount_overlays(&d2_mod::resolve_asset_overlays([(mod_dir.as_path(), &manifest)]).unwrap()).unwrap();

        let worn = |model: Option<&str>| {
            let items = [("plt", "tors"), ("ssd", "rarm"), ("buc", "larm")].into_iter().chain(model.map(|m| (m, WORN_AS)));
            items.map(|(a, b)| (a.to_owned(), b.to_owned())).collect::<Vec<_>>()
        };
        let paladin = 3;
        let looks = [(paladin, None), (paladin, Some("test_knight")), (paladin, Some("nobody")), (1, Some("test_knight"))];
        let looks = prepare(&root, &looks.map(|(class, model)| (class, worn(model)))).unwrap();
        println!("{}", looks.join("\n"));
        assert!(looks[0].contains("items 2 "));
        assert!(looks[1].contains("model test_knight") && looks[1].contains("items 1 "), "its shield is hidden");
        assert_eq!(looks[2], looks[0], "a model nobody has is the class's own");
        assert!(!looks[3].contains("test_knight"), "it fits no sorceress");

        // The character screen dresses him from the same list.
        use d2r_render::world_host::frontend::specs::stage_specs_lobby_confirmed;
        let live = ("Knight".to_owned(), "Paladin".to_owned(), [0xff; 11], [0xff; 11], Vec::new(), 1);
        for (model, shown) in [(None, false), (Some("test_knight"), true)] {
            let kept = vec![model.map(|m: &str| (m.to_owned(), WORN_AS.to_owned())).into_iter().collect()];
            let (stages, _) = stage_specs_lobby_confirmed(&root, true, false, false, std::slice::from_ref(&live), &kept).unwrap();
            let entity = &stages.iter().flat_map(|s| &s.heroes).next().unwrap().hero.entity;
            assert_eq!(entity.contains("/custom/test_knight/"), shown, "{entity}");
        }

        // A package whose files are gone after the start still leaves a hero to see.
        std::fs::remove_file(package.join(home).join("paladin.json")).unwrap();
        let looks = prepare(&root, &[(paladin, worn(Some("test_knight")))]).unwrap();
        assert!(!looks[0].contains("test_knight"));
        std::fs::remove_dir_all(&mod_dir).unwrap();
    }
}

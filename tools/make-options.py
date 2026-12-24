"""Write D2RLOADER-OPTIONS.toml: every D2RLoader option with ESR's value and what the engine does with it.
Refuses to replace a file that was edited by hand (use --force)."""
import re, sys, tomllib, hashlib, pathlib
R = pathlib.Path(__file__).resolve().parent.parent
OUT = R / "D2RLOADER-OPTIONS.toml"
raw = re.sub(rb"[^\t\n\x20-\x7e]", b"", (R / "run/loader142/D2RCore.default.toml").read_bytes()).decode()
raw = raw[raw.index("[d2rcore.game_rules]"):]
esr_raw = (R / "mods/esr/d2rloader/config/d2rloader.toml").read_text("utf8")
def flat(x, p=""):
    o = {}
    for k, v in x.items(): o.update(flat(v, p + k + ".") if isinstance(v, dict) else {p + k: v})
    return o
default, esr = flat(tomllib.loads(raw)), flat(tomllib.loads(esr_raw))
W, S, N, X = "WORKS", "SERVER ONLY", "MISSING", "NOT NEEDED"
G, A, I, P, T, V, H, L, B, D = ("d2rcore.game_rules.", "d2rcore.automap.", "d2rcore.items.", "d2rcore.player.", "d2rcore.stash.",
    "d2rcore.shop.", "d2rcore.monster_hud.", "d2rloader.", "d2rloader.backups.", "d2rloader.advanced.")
state = {}
for k in ["hit_chance_min_percent", "hit_chance_max_percent", "running_block_percent", "running_defense_percent", "magic_find_unique_factor",
          "magic_find_set_factor", "magic_find_rare_factor", "players_command_max", "monster_life_players_max", "monster_experience_players_max",
          "monster_density_percent", "unique_pack_count_percent", "baal_wave_delay_frames", "gamble_offer_max", "death_gold_loss_percent",
          "item_percent_stat_fix", "larzuk_magic_socket_cap"]: state[G + k] = (W, "")
for k in ["avoid", "dodge", "evade"]: state[G + k + "_chance_max_percent"] = (W, "ESR's dodge-avoid-evade-cap plugin also sets this (75) and wins.")
state[G + "monster_drop_item_cap"] = (W, "ESR's monster-drop-cap plugin also sets this (50) and wins.")
state[G + "carried_gold_limit"] = (W, "ESR's gold-capacities plugin sets 1000000 per level and wins.")
for k in ["shared_stash_gold_per_tab", "personal_stash_gold_limit"]: state[G + k] = (W, "ESR's gold-capacities plugin sets 2000000000 and wins.")
for k in ["aura_enchanted_selection", "bind_demon_curse_selection"]: state[G + k] = (N, "The engine reads the value but does nothing with it yet.")
state[G + "retail_34_regeneration"] = (N, "")
for k in default:
    if k.startswith(A): state[k] = (W, "Shows this engine's own version." if k.endswith("version") else "")
state[A + "show_game_id"] = (N, "Games here have no ID to show yet.")
state[I + "show_ground_sockets"] = (W, "Not looked at on screen yet.")
state[I + "floor_item_display_limit"] = (W, "Not looked at on screen yet.")
state[I + "maximum_sockets"] = (W, "")
for k in ["display_item_levels", "item_stat_ranges", "item_stat_ranges_always", "relocate_blocked_monster_drops"]: state[I + k] = (N, "")
for k in ["enabled", "pickup_range_percent", "stationary_pickup", "stationary_just_dropped_delay_ms", "stationary_default_delay_ms", "direct_pickup_retry_cooldown_ms"]:
    state["d2rcore.gold." + k] = (W, "ESR's gold-pickup-range plugin also sets this and wins." if k != "stationary_pickup" else "")
state[P + "enable_respec"] = (W, "")
state[P + "always_enable_rotw_legacy_graphics_keybind"] = (N, "")
state[P + "drop_mercenary_equipment_on_hire"] = (W, "")
state[T + "add_shared_tabs"] = (N, "")
state[T + "set_materials_limit"] = (W, "D2RLoader stops at 255. This engine takes 1 to 1000000. The stash shows 10000 and more in short form, such as 65k.")
state[T + "use_shared_gold_for_payments"] = (N, "")
for k in ["stock_refresh_enabled", "stock_refresh_price", "stock_refresh_price_per_level"]: state[V + k] = (W, "")
for k in default:
    if k.startswith(H): state[k] = (N, "")
state["d2rcore.save_format.mode"] = (X, "This engine has its own save format without these limits, and live saves are not converted.")
for k in ["default_mod", "launch_arguments", "check_for_updates"]: state[L + k] = (X, "This belongs to the D2RLoader launcher. Tell me if you want something like it.")
for k in ["skip_title_screen", "show_tcpip_button", "always_generate_new_maps", "keep_maps_per_difficulty", "custom_shader_cast_shadows", "text_locale", "audio_locale"]: state[L + k] = (N, "")
for k in ["enabled", "retained_sessions", "shared_stashes"]: state[B + k] = (N, "")
for k in ["entity_pool_mb", "model_cache_capacity"]: state[D + k] = (X, "It raises a memory limit of the original game's program.")
for k in ["game_port", "automatic_port_mapping", "hosting_check"]: state[D + k] = (N, "")
for k in ["allow_global_extensions", "allow_mod_extensions", "ask_before_mod_extensions", "trusted_mods"]: state[D + k] = (X, "D2RLoader's DLL plugins cannot run in this engine; their features are ported instead.")
state[D + "write_crash_dumps"] = (N, "")
for k in default:
    if k.startswith("d2rloader.developer"): state[k] = (N, "")
missing = set(default) | set(esr); missing -= set(state)
assert not missing and not set(state) - set(default) - set(esr), (missing, set(state) - set(default) - set(esr))
def lit(v):
    if isinstance(v, bool): return str(v).lower()
    if isinstance(v, str): return '"' + v.replace("\\", "\\\\").replace('"', '\\"') + '"'
    if isinstance(v, list): return "[" + ", ".join(map(lit, v)) + "]"
    return str(v)
count = {s: sum(v[0] == s for v in state.values()) for s in (W, N, X)}
out = [f"""# Every D2RLoader 1.4.2 option ({len(state)}), for you to choose from.
#
# How to use this file:
#   Change the value after "=" to what you want. Each one starts at ESR's current value.
#   Tell me when you are done. I will then build your choices into the engine.
#   To leave something out completely, write  # DROP  after the value.
#
# "State" says what this engine does with the option today:
#   WORKS       {count[W]:3}  the engine follows the value
#   MISSING     {count[N]:3}  the feature still has to be written
#   NOT NEEDED  {count[X]:3}  it only makes sense for the original game's program or launcher
#
# The explanations are D2RLoader's own text. Do not publish this file without asking its author.
# The options of ESR's separate plugins are not in here.
"""]
sect, notes = "", []
def emit(key, name, val, about):
    s, n = state[key]
    out.extend(about); d = default.get(key)
    shown = esr.get(key, val)
    out.append(f"# State: {s}." + (f" {n}" if n else ""))
    out.append("# D2RLoader default: " + (lit(d) if key in default else "\"retail\" (only a mod can set this)") + ("" if key in esr else ". ESR does not set it, so the default counts."))
    out.append(f"{name} = {lit(shown)}\n")
for line in raw.splitlines():
    if m := re.match(r"\[(.+)\]$", line): sect = m[1]; out += [f"#{'=' * 78}", line, ""]; notes = []
    elif m := re.match(r"(\w+) = ", line): emit(f"{sect}.{m[1]}", m[1], default[f"{sect}.{m[1]}"], notes); notes = []
    elif line.startswith("#=") : notes = []
    elif line.startswith("#"): notes.append(line)
    elif notes and not line: notes = notes if sect == "" else notes
out += [f"#{'=' * 78}", "# Only a mod can set these. They are not in D2RLoader's own file.", "", "[d2rcore.save_format]", ""]
emit("d2rcore.save_format.mode", "mode", "extended", ['# "retail" saves like the normal game. "extended" stores the higher ids of large mods.'])
out += ["[d2rcore.fonts]", "# Extra fonts by name, such as  MyFont = \"MyFont.ttf\". ESR sets none.", "# State: MISSING.", "",
        "[d2rloader.plugins]", "# The order in which plugins start:  load_order = [\"first\", \"*\", \"last\"]. ESR sets none.", "# State: NOT NEEDED. Plugins are ported into the engine.", ""]
text = "\n".join(out)
chk = tomllib.loads(text); assert {**{k: v for k, v in default.items()}, **esr} == flat(chk)
if OUT.exists() and "--force" not in sys.argv and OUT.read_text("utf8") != text: sys.exit("D2RLOADER-OPTIONS.toml was edited; not replaced")
OUT.write_text(text, "utf8", newline="\n"); print(len(state), count)

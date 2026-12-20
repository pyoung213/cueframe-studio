//! Cmd/Ctrl+K: the editor's actions by name. One table names each action and its shortcut, so
//! the keyboard and the palette never disagree; the editor decides what an action does and
//! why it can't run right now.

use cueframe_core::Parameter;
use iced::keyboard::{Key, Modifiers, key::Named};

/// Where an action is listed when nothing is being searched for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Transport,
    Selection,
    Story,
    Automation,
    Mixing,
    Workspace,
}

impl Group {
    pub fn name(self) -> &'static str {
        match self {
            Group::Transport => "Playback",
            Group::Selection => "Clips and ranges",
            Group::Story => "Story",
            Group::Automation => "Fades and automation",
            Group::Mixing => "Tracks and mixing",
            Group::Workspace => "Project and view",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    PlayPause,
    ToStart,
    StepBack,
    StepForward,
    Split,
    Delete,
    TrimStart,
    TrimEnd,
    FadeIn,
    FadeOut,
    Crossfade,
    Automation,
    Automate(Parameter),
    Pencil,
    RenameClip,
    MarkIn,
    MarkOut,
    ClearMarks,
    LiftMarked,
    PreviousMark,
    NextMark,
    Undo,
    Redo,
    NewScene,
    SplitScene,
    Import,
    Export,
    ZoomIn,
    ZoomOut,
    Fit,
    Snap,
    Loop,
    Story,
    Media,
    Narration,
    Voices,
    RenameTrack,
    MuteTrack,
    SoloTrack,
    TrackMix,
    CheckSound,
    CheckEdit,
    Captions,
    Commands,
    Deselect,
    Projects,
}

/// A key, with or without the platform's command key (Cmd on macOS, Ctrl elsewhere) and Shift.
#[derive(Clone, Copy, Debug)]
pub struct Keys {
    key: Press,
    command: bool,
    shift: bool,
}

#[derive(Clone, Copy, Debug)]
enum Press {
    Char(&'static str),
    Named(Named),
}

const fn automate(parameter: Parameter, name: &'static str) -> Entry {
    Entry {
        act: Act::Automate(parameter),
        group: Group::Automation,
        name,
        also: "automation curve envelope knob control",
        keys: None,
    }
}

const fn plain(key: &'static str) -> Keys {
    Keys {
        key: Press::Char(key),
        command: false,
        shift: false,
    }
}

const fn named(key: Named) -> Keys {
    Keys {
        key: Press::Named(key),
        command: false,
        shift: false,
    }
}

const fn command(key: &'static str, shift: bool) -> Keys {
    Keys {
        key: Press::Char(key),
        command: true,
        shift,
    }
}

pub struct Entry {
    pub act: Act,
    pub group: Group,
    pub name: &'static str,
    /// Extra words people search by.
    pub also: &'static str,
    pub keys: Option<Keys>,
}

pub const ACTIONS: &[Entry] = &[
    Entry {
        act: Act::PlayPause,
        group: Group::Transport,
        name: "Play or pause",
        also: "playback stop",
        keys: Some(named(Named::Space)),
    },
    Entry {
        act: Act::ToStart,
        group: Group::Transport,
        name: "Go to start",
        also: "home rewind beginning",
        keys: Some(named(Named::Home)),
    },
    Entry {
        act: Act::StepBack,
        group: Group::Transport,
        name: "Step back one frame",
        also: "previous nudge left",
        keys: Some(named(Named::ArrowLeft)),
    },
    Entry {
        act: Act::StepForward,
        group: Group::Transport,
        name: "Step forward one frame",
        also: "next nudge right",
        keys: Some(named(Named::ArrowRight)),
    },
    Entry {
        act: Act::Split,
        group: Group::Selection,
        name: "Split clip at playhead",
        also: "cut razor blade",
        keys: Some(plain("s")),
    },
    Entry {
        act: Act::Delete,
        group: Group::Selection,
        name: "Delete clip",
        also: "remove",
        keys: Some(named(Named::Backspace)),
    },
    Entry {
        act: Act::TrimStart,
        group: Group::Selection,
        name: "Trim clip start to playhead",
        also: "edge in shorten",
        keys: Some(plain("q")),
    },
    Entry {
        act: Act::TrimEnd,
        group: Group::Selection,
        name: "Trim clip end to playhead",
        also: "edge out shorten",
        keys: Some(plain("w")),
    },
    Entry {
        act: Act::FadeIn,
        group: Group::Automation,
        name: "Fade in to playhead",
        also: "start volume ramp",
        keys: Some(plain("[")),
    },
    Entry {
        act: Act::FadeOut,
        group: Group::Automation,
        name: "Fade out from playhead",
        also: "end volume ramp",
        keys: Some(plain("]")),
    },
    Entry {
        act: Act::Crossfade,
        group: Group::Automation,
        name: "Add or remove crossfade",
        also: "join splice blend overlap equal power",
        keys: Some(plain("c")),
    },
    Entry {
        act: Act::Automation,
        group: Group::Automation,
        name: "Show or hide automation",
        also: "curve volume pan envelope points",
        keys: Some(plain("a")),
    },
    automate(Parameter::Volume, "Automate volume"),
    automate(Parameter::Pan, "Automate pan"),
    automate(Parameter::DeEss, "Automate de-esser"),
    automate(Parameter::Warmth, "Automate warmth"),
    automate(Parameter::Clarity, "Automate clarity"),
    automate(Parameter::Air, "Automate air"),
    automate(Parameter::Evenness, "Automate evenness"),
    Entry {
        act: Act::Pencil,
        group: Group::Automation,
        name: "Draw automation with the pencil",
        also: "freehand curve brush",
        keys: Some(plain("b")),
    },
    Entry {
        act: Act::RenameClip,
        group: Group::Selection,
        name: "Rename clip",
        also: "label title",
        keys: None,
    },
    Entry {
        act: Act::MarkIn,
        group: Group::Selection,
        name: "Mark in",
        also: "range start set",
        keys: Some(plain("i")),
    },
    Entry {
        act: Act::MarkOut,
        group: Group::Selection,
        name: "Mark out",
        also: "range end set",
        keys: Some(plain("o")),
    },
    Entry {
        act: Act::ClearMarks,
        group: Group::Selection,
        name: "Clear marks",
        also: "range remove",
        keys: Some(plain("x")),
    },
    Entry {
        act: Act::LiftMarked,
        group: Group::Selection,
        name: "Lift marked range",
        also: "remove cut ripple delete range",
        keys: None,
    },
    Entry {
        act: Act::PreviousMark,
        group: Group::Transport,
        name: "Jump to previous marker",
        also: "go back edge scene",
        keys: Some(named(Named::ArrowUp)),
    },
    Entry {
        act: Act::NextMark,
        group: Group::Transport,
        name: "Jump to next marker",
        also: "go forward edge scene",
        keys: Some(named(Named::ArrowDown)),
    },
    Entry {
        act: Act::Undo,
        group: Group::Workspace,
        name: "Undo",
        also: "revert back",
        keys: Some(command("z", false)),
    },
    Entry {
        act: Act::Redo,
        group: Group::Workspace,
        name: "Redo",
        also: "again",
        keys: Some(command("z", true)),
    },
    Entry {
        act: Act::NewScene,
        group: Group::Story,
        name: "New scene",
        also: "mark section chapter add",
        keys: None,
    },
    Entry {
        act: Act::SplitScene,
        group: Group::Story,
        name: "Split scene at playhead",
        also: "divide section",
        keys: None,
    },
    Entry {
        act: Act::Import,
        group: Group::Workspace,
        name: "Import media",
        also: "add file open",
        keys: Some(command("i", false)),
    },
    Entry {
        act: Act::Export,
        group: Group::Workspace,
        name: "Export",
        also: "render save video audio",
        keys: Some(command("e", false)),
    },
    Entry {
        act: Act::Loop,
        group: Group::Transport,
        name: "Loop on or off",
        also: "repeat cycle marked range clip",
        keys: Some(plain("l")),
    },
    Entry {
        act: Act::ZoomIn,
        group: Group::Workspace,
        name: "Zoom in",
        also: "timeline closer",
        keys: Some(plain("=")),
    },
    Entry {
        act: Act::ZoomOut,
        group: Group::Workspace,
        name: "Zoom out",
        also: "timeline farther",
        keys: Some(plain("-")),
    },
    Entry {
        act: Act::Fit,
        group: Group::Workspace,
        name: "Fit project in timeline",
        also: "zoom all whole everything",
        keys: Some(plain("0")),
    },
    Entry {
        act: Act::Snap,
        group: Group::Workspace,
        name: "Turn snapping on or off",
        also: "magnet grid guides",
        keys: Some(plain("n")),
    },
    Entry {
        act: Act::Story,
        group: Group::Story,
        name: "Show or hide story",
        also: "transcript outline panel",
        keys: None,
    },
    Entry {
        act: Act::Media,
        group: Group::Workspace,
        name: "Open media",
        also: "library files drawer",
        keys: None,
    },
    Entry {
        act: Act::Narration,
        group: Group::Story,
        name: "Open narration",
        also: "voice script direct drawer",
        keys: None,
    },
    Entry {
        act: Act::Voices,
        group: Group::Story,
        name: "Open voices",
        also: "profiles clone drawer",
        keys: None,
    },
    Entry {
        act: Act::RenameTrack,
        group: Group::Mixing,
        name: "Rename track",
        also: "label title lane speaker",
        keys: Some(command("r", false)),
    },
    Entry {
        act: Act::MuteTrack,
        group: Group::Mixing,
        name: "Mute or unmute track",
        also: "silence lane quiet",
        keys: None,
    },
    Entry {
        act: Act::SoloTrack,
        group: Group::Mixing,
        name: "Solo track on or off",
        also: "alone isolate lane",
        keys: None,
    },
    Entry {
        act: Act::TrackMix,
        group: Group::Mixing,
        name: "Open track mix",
        also: "rack tone eq compressor volume lane",
        keys: None,
    },
    Entry {
        act: Act::CheckSound,
        group: Group::Mixing,
        name: "Check sound",
        also: "loudness lufs clipping analyze",
        keys: None,
    },
    Entry {
        act: Act::CheckEdit,
        group: Group::Story,
        name: "Check edit",
        also: "problems gaps missing media review",
        keys: None,
    },
    Entry {
        act: Act::Captions,
        group: Group::Story,
        name: "Edit captions",
        also: "subtitles words text srt",
        keys: None,
    },
    Entry {
        act: Act::Deselect,
        group: Group::Selection,
        name: "Clear selection",
        also: "deselect escape",
        keys: Some(named(Named::Escape)),
    },
    Entry {
        act: Act::Projects,
        group: Group::Workspace,
        name: "Projects and checkpoints",
        also: "open switch restore",
        keys: None,
    },
    Entry {
        act: Act::Commands,
        group: Group::Workspace,
        name: "All commands and keys",
        also: "help keys palette",
        keys: Some(command("k", false)),
    },
];

/// How an action is listed, with its shortcut.
pub fn entry(act: Act) -> Option<&'static Entry> {
    ACTIONS.iter().find(|entry| entry.act == act)
}

/// The action a key press runs, if any.
pub fn bound(key: &Key, modifiers: Modifiers) -> Option<Act> {
    let delete = matches!(key.as_ref(), Key::Named(Named::Delete));
    ACTIONS.iter().find_map(|entry| {
        let keys = entry.keys?;
        let pressed = match (keys.key, key.as_ref()) {
            (Press::Char(want), Key::Character(got)) => want == got || (want == "=" && got == "+"),
            (Press::Named(want), Key::Named(got)) => {
                want == got || (delete && want == Named::Backspace)
            }
            _ => false,
        };
        (pressed
            && keys.command == modifiers.command()
            && (!keys.command || keys.shift == modifiers.shift()))
        .then_some(entry.act)
    })
}

/// How a shortcut reads on this platform.
pub fn label(keys: Keys) -> String {
    label_on(keys, cfg!(target_os = "macos"))
}

/// A button's tooltip: what it does, then its shortcut.
pub fn hint(name: &str, act: Act) -> String {
    match entry(act).and_then(|entry| entry.keys) {
        Some(keys) => format!("{name} · {}", label(keys)),
        None => name.to_owned(),
    }
}

fn label_on(keys: Keys, mac: bool) -> String {
    let pick = |on_mac, elsewhere| if mac { on_mac } else { elsewhere };
    let mut out = String::new();
    if keys.command {
        out.push_str(pick("⌘", "Ctrl+"));
    }
    if keys.shift {
        out.push_str(pick("⇧", "Shift+"));
    }
    match keys.key {
        Press::Char(c) => out.push_str(&c.to_uppercase()),
        Press::Named(named) => out.push_str(match named {
            Named::Space => "Space",
            Named::Home => "Home",
            Named::ArrowLeft => "←",
            Named::ArrowRight => "→",
            Named::ArrowUp => "↑",
            Named::ArrowDown => "↓",
            Named::Backspace => pick("⌫", "Backspace"),
            Named::Escape => "Esc",
            _ => "?",
        }),
    }
    out
}

/// Entries matching every word of the query, best first: names starting with the query, then
/// names containing each word, then the extra words. With no query, everything by group.
pub fn search(query: &str) -> Vec<&'static Entry> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut found: Vec<(u8, usize, &Entry)> = ACTIONS
        .iter()
        .enumerate()
        .filter_map(|(order, entry)| {
            let name = entry.name.to_lowercase();
            let all = format!("{name} {}", entry.also);
            if !words.iter().all(|w| all.contains(w)) {
                return None;
            }
            let rank = if name.starts_with(&query) {
                0
            } else if words.iter().all(|w| name.contains(w)) {
                1
            } else {
                2
            };
            Some((rank, order, entry))
        })
        .collect();
    let group = |entry: &Entry| query.is_empty().then_some(entry.group);
    found.sort_by_key(|(rank, order, entry)| (*rank, group(entry), *order));
    found.into_iter().map(|(_, _, entry)| entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acts(query: &str) -> Vec<Act> {
        search(query).into_iter().map(|e| e.act).collect()
    }

    #[test]
    fn search_finds_actions_by_name_and_synonym_best_first() {
        assert_eq!(acts("").len(), ACTIONS.len());
        assert_eq!(acts("split")[..2], [Act::Split, Act::SplitScene]);
        assert_eq!(acts("scene")[0], Act::NewScene);
        assert_eq!(acts("cut"), vec![Act::Split, Act::LiftMarked]);
        assert_eq!(acts("trim")[..2], [Act::TrimStart, Act::TrimEnd]);
        assert_eq!(acts("marker")[..2], [Act::PreviousMark, Act::NextMark]);
        assert_eq!(acts("LUFS"), vec![Act::CheckSound]);
        assert_eq!(acts("split scene"), vec![Act::SplitScene]);
        assert_eq!(acts("nothing like this"), vec![]);
    }

    #[test]
    fn shortcuts_run_their_listed_action_only_with_the_right_modifiers() {
        let none = Modifiers::empty();
        let cmd = Modifiers::COMMAND;
        let s = Key::Character("s".into());
        let z = Key::Character("z".into());
        assert_eq!(bound(&s, none), Some(Act::Split));
        assert_eq!(bound(&s, cmd), None, "⌘S is not split");
        assert_eq!(bound(&z, cmd), Some(Act::Undo));
        assert_eq!(bound(&z, cmd | Modifiers::SHIFT), Some(Act::Redo));
        assert_eq!(bound(&z, none), None);
        assert_eq!(bound(&Key::Named(Named::Delete), none), Some(Act::Delete));
        assert_eq!(bound(&Key::Character("+".into()), none), Some(Act::ZoomIn));
        // Every shortcut shown in the palette runs the action it is shown beside, so no two clash.
        for entry in ACTIONS {
            if let Some(keys) = entry.keys {
                let key = match keys.key {
                    Press::Char(c) => Key::Character(c.into()),
                    Press::Named(n) => Key::Named(n),
                };
                let mut modifiers = none;
                if keys.command {
                    modifiers |= cmd;
                }
                if keys.shift {
                    modifiers |= Modifiers::SHIFT;
                }
                assert_eq!(bound(&key, modifiers), Some(entry.act), "{}", label(keys));
            }
        }
    }

    #[test]
    fn everyday_words_find_the_action_and_its_shortcut() {
        let first = |query: &str| {
            let entry = search(query)[0];
            (entry.act, entry.keys.map(|keys| label_on(keys, true)))
        };
        assert_eq!(first("cut"), (Act::Split, Some("S".into())));
        assert_eq!(first("fade"), (Act::FadeIn, Some("[".into())));
        assert_eq!(acts("rename"), [Act::RenameClip, Act::RenameTrack]);
        assert_eq!(first("rename track").1.unwrap(), "⌘R");
        assert_eq!(first("loudness"), (Act::CheckSound, None));
    }

    #[test]
    fn shortcuts_read_as_the_platform_writes_them() {
        let keys = |act| entry(act).unwrap().keys.unwrap();
        for (act, mac, elsewhere) in [
            (Act::Redo, "⌘⇧Z", "Ctrl+Shift+Z"),
            (Act::Commands, "⌘K", "Ctrl+K"),
            (Act::Delete, "⌫", "Backspace"),
            (Act::Split, "S", "S"),
        ] {
            assert_eq!(label_on(keys(act), true), mac);
            assert_eq!(label_on(keys(act), false), elsewhere);
        }
        assert!(
            ACTIONS
                .iter()
                .filter_map(|e| e.keys)
                .all(|keys| !label(keys).contains('?'))
        );
    }
}

//! Cmd/Ctrl+K: the editor's actions by name. One table names each action and its shortcut, so
//! the keyboard and the palette never disagree; the editor decides what an action does and
//! whether it applies right now.

use cueframe_core::Parameter;
use iced::keyboard::{Key, Modifiers, key::Named};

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
    CheckSound,
    Captions,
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
    pub name: &'static str,
    /// Extra words people search by.
    pub also: &'static str,
    pub keys: Option<Keys>,
}

pub const ACTIONS: &[Entry] = &[
    Entry {
        act: Act::PlayPause,
        name: "Play or pause",
        also: "playback stop",
        keys: Some(named(Named::Space)),
    },
    Entry {
        act: Act::ToStart,
        name: "Go to start",
        also: "home rewind beginning",
        keys: Some(named(Named::Home)),
    },
    Entry {
        act: Act::StepBack,
        name: "Step back one frame",
        also: "previous nudge left",
        keys: Some(named(Named::ArrowLeft)),
    },
    Entry {
        act: Act::StepForward,
        name: "Step forward one frame",
        also: "next nudge right",
        keys: Some(named(Named::ArrowRight)),
    },
    Entry {
        act: Act::Split,
        name: "Split clip at playhead",
        also: "cut razor blade",
        keys: Some(plain("s")),
    },
    Entry {
        act: Act::Delete,
        name: "Delete clip",
        also: "remove",
        keys: Some(named(Named::Backspace)),
    },
    Entry {
        act: Act::TrimStart,
        name: "Trim clip start to playhead",
        also: "edge in shorten",
        keys: Some(plain("q")),
    },
    Entry {
        act: Act::TrimEnd,
        name: "Trim clip end to playhead",
        also: "edge out shorten",
        keys: Some(plain("w")),
    },
    Entry {
        act: Act::FadeIn,
        name: "Fade in to playhead",
        also: "start volume ramp",
        keys: Some(plain("[")),
    },
    Entry {
        act: Act::FadeOut,
        name: "Fade out from playhead",
        also: "end volume ramp",
        keys: Some(plain("]")),
    },
    Entry {
        act: Act::Crossfade,
        name: "Add or remove crossfade",
        also: "join splice blend overlap equal power",
        keys: Some(plain("c")),
    },
    Entry {
        act: Act::Automation,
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
        name: "Draw automation with the pencil",
        also: "freehand curve brush",
        keys: Some(plain("b")),
    },
    Entry {
        act: Act::RenameClip,
        name: "Rename clip",
        also: "label title",
        keys: None,
    },
    Entry {
        act: Act::MarkIn,
        name: "Mark in",
        also: "range start set",
        keys: Some(plain("i")),
    },
    Entry {
        act: Act::MarkOut,
        name: "Mark out",
        also: "range end set",
        keys: Some(plain("o")),
    },
    Entry {
        act: Act::ClearMarks,
        name: "Clear marks",
        also: "range remove",
        keys: Some(plain("x")),
    },
    Entry {
        act: Act::LiftMarked,
        name: "Lift marked range",
        also: "remove cut ripple delete range",
        keys: None,
    },
    Entry {
        act: Act::PreviousMark,
        name: "Jump to previous marker",
        also: "go back edge scene",
        keys: Some(named(Named::ArrowUp)),
    },
    Entry {
        act: Act::NextMark,
        name: "Jump to next marker",
        also: "go forward edge scene",
        keys: Some(named(Named::ArrowDown)),
    },
    Entry {
        act: Act::Undo,
        name: "Undo",
        also: "revert back",
        keys: Some(command("z", false)),
    },
    Entry {
        act: Act::Redo,
        name: "Redo",
        also: "again",
        keys: Some(command("z", true)),
    },
    Entry {
        act: Act::NewScene,
        name: "New scene",
        also: "mark section chapter add",
        keys: None,
    },
    Entry {
        act: Act::SplitScene,
        name: "Split scene at playhead",
        also: "divide section",
        keys: None,
    },
    Entry {
        act: Act::Import,
        name: "Import media",
        also: "add file open",
        keys: Some(command("i", false)),
    },
    Entry {
        act: Act::Export,
        name: "Export",
        also: "render save video audio",
        keys: Some(command("e", false)),
    },
    Entry {
        act: Act::Loop,
        name: "Loop on or off",
        also: "repeat cycle marked range clip",
        keys: Some(plain("l")),
    },
    Entry {
        act: Act::ZoomIn,
        name: "Zoom in",
        also: "timeline closer",
        keys: Some(plain("=")),
    },
    Entry {
        act: Act::ZoomOut,
        name: "Zoom out",
        also: "timeline farther",
        keys: Some(plain("-")),
    },
    Entry {
        act: Act::Fit,
        name: "Fit project in timeline",
        also: "zoom all whole everything",
        keys: Some(plain("0")),
    },
    Entry {
        act: Act::Snap,
        name: "Turn snapping on or off",
        also: "magnet grid guides",
        keys: Some(plain("n")),
    },
    Entry {
        act: Act::Story,
        name: "Show or hide story",
        also: "transcript outline panel",
        keys: None,
    },
    Entry {
        act: Act::Media,
        name: "Open media",
        also: "library files drawer",
        keys: None,
    },
    Entry {
        act: Act::Narration,
        name: "Open narration",
        also: "voice script direct drawer",
        keys: None,
    },
    Entry {
        act: Act::Voices,
        name: "Open voices",
        also: "profiles clone drawer",
        keys: None,
    },
    Entry {
        act: Act::CheckSound,
        name: "Check sound",
        also: "loudness lufs clipping analyze",
        keys: None,
    },
    Entry {
        act: Act::Captions,
        name: "Edit captions",
        also: "subtitles words text srt",
        keys: None,
    },
    Entry {
        act: Act::Deselect,
        name: "Clear selection",
        also: "deselect escape",
        keys: Some(named(Named::Escape)),
    },
    Entry {
        act: Act::Projects,
        name: "Projects and checkpoints",
        also: "open switch restore",
        keys: None,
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
    let mut out = String::new();
    if keys.command {
        out.push_str(if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        });
    }
    if keys.shift {
        out.push_str(if cfg!(target_os = "macos") {
            "⇧"
        } else {
            "Shift+"
        });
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
            Named::Backspace => "⌫",
            Named::Escape => "Esc",
            _ => "?",
        }),
    }
    out
}

/// Entries matching every word of the query, best first: names starting with the query, then
/// names containing each word, then the extra words.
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
    found.sort_by_key(|(rank, order, _)| (*rank, *order));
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
        // Every shortcut shown in the palette runs the action it is shown beside.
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
}

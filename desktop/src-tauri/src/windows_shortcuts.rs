//! Windows hotkeys, with the same IPC contract as the Mac ones.
//!
//! One thread owns them all. From the press of a shortcut until its key is up,
//! the key's other combinations belong to it as well. Windows repeats a held
//! key, so letting go of Alt a moment before D would otherwise press Ctrl+D in
//! the app in front, where it may delete a file. macOS keeps the key from other
//! apps by itself.
//!
//! The usual plugin can't do this: Windows reports a press once more when
//! another hotkey is registered meanwhile, and the plugin would pass that on.
use serde::Serialize;
use std::{collections::HashMap, mem, ptr, sync::mpsc, thread};
use tauri::{
    ipc::Channel,
    plugin::{Builder, TauriPlugin},
    Manager, State, Wry,
};
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut, ShortcutState};
use windows_sys::Win32::{
    System::Threading::{GetCurrentThreadId, INFINITE},
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
            MOD_SHIFT, MOD_WIN,
        },
        WindowsAndMessaging::{
            MsgWaitForMultipleObjectsEx, PeekMessageW, PostThreadMessageW, MSG,
            MWMO_INPUTAVAILABLE, PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, WM_APP, WM_HOTKEY,
        },
    },
};

const UNAVAILABLE: &str = "shortcut_unavailable";
/// How often to look whether a held key is up, because Windows doesn't tell.
/// In practice every 16 ms, when its clock ticks.
const LOOK_EVERY_MS: u32 = 5;

#[derive(Clone, Serialize)]
struct ShortcutEvent {
    shortcut: String,
    id: u32,
    state: ShortcutState,
}

/// A key and its modifiers, in the numbers Windows has for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Hotkey {
    modifiers: u8,
    key: u8,
}

impl Hotkey {
    fn new(shortcut: &Shortcut) -> Option<Self> {
        let mut modifiers = 0;
        for (modifier, number) in [
            (Modifiers::ALT, MOD_ALT),
            (Modifiers::CONTROL, MOD_CONTROL),
            (Modifiers::SHIFT, MOD_SHIFT),
            (Modifiers::SUPER | Modifiers::META, MOD_WIN),
        ] {
            if shortcut.mods.intersects(modifier) {
                modifiers |= number as u8;
            }
        }
        let key = virtual_key(shortcut.key)?;
        Some(Self { modifiers, key })
    }

    /// Windows hands this number back when the hotkey is pressed.
    fn id(self) -> i32 {
        i32::from(self.modifiers) << 8 | i32::from(self.key)
    }

    fn from_id(id: usize) -> Self {
        Self {
            modifiers: (id >> 8) as u8,
            key: id as u8,
        }
    }

    /// What is left of it when some or all of its modifiers are let go.
    fn smaller(self) -> impl Iterator<Item = Self> {
        (0..self.modifiers)
            .filter(move |some| some & self.modifiers == *some)
            .map(move |modifiers| Self { modifiers, ..self })
    }
}

fn virtual_key(key: Code) -> Option<u8> {
    let name = key.to_string();
    // Letters and digits have the number of their character.
    let printed = name
        .strip_prefix("Key")
        .or_else(|| name.strip_prefix("Digit"));
    if let Some(&[character]) = printed.map(str::as_bytes) {
        return Some(character);
    }
    if let Some(number) = name.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
        return (1..=24).contains(&number).then(|| 0x6f + number);
    }
    Some(match key {
        Code::Escape => 0x1b,
        Code::Space => 0x20,
        Code::PageUp => 0x21,
        Code::PageDown => 0x22,
        Code::End => 0x23,
        Code::Home => 0x24,
        Code::ArrowLeft => 0x25,
        Code::ArrowUp => 0x26,
        Code::ArrowRight => 0x27,
        Code::ArrowDown => 0x28,
        Code::Insert => 0x2d,
        Code::Delete => 0x2e,
        _ => return None,
    })
}

/// What Windows does for us, apart so that the rest can be tested without it.
trait Keyboard {
    /// False when another app has this one, or Windows itself.
    fn take(&mut self, hotkey: Hotkey) -> bool;
    fn give_back(&mut self, hotkey: Hotkey);
    fn is_down(&self, key: u8) -> bool;
}

/// Hotkeys belong to the thread that takes them.
struct ThisThread;

impl Keyboard for ThisThread {
    fn take(&mut self, hotkey: Hotkey) -> bool {
        let modifiers = u32::from(hotkey.modifiers) | MOD_NOREPEAT;
        unsafe { RegisterHotKey(ptr::null_mut(), hotkey.id(), modifiers, hotkey.key.into()) != 0 }
    }
    fn give_back(&mut self, hotkey: Hotkey) {
        unsafe { UnregisterHotKey(ptr::null_mut(), hotkey.id()) };
    }
    fn is_down(&self, key: u8) -> bool {
        unsafe { GetAsyncKeyState(key.into()) < 0 }
    }
}

/// Is told true when the shortcut is pressed, and false when its key is up.
type Listener = Box<dyn Fn(bool) + Send>;

/// A key that is down, and what goes back to other apps once it's up.
struct Held {
    pressed: Hotkey,
    borrowed: Vec<Hotkey>,
}

struct Hotkeys<K> {
    keyboard: K,
    listeners: HashMap<Hotkey, Listener>,
    held: Vec<Held>,
}

impl<K: Keyboard> Hotkeys<K> {
    fn new(keyboard: K) -> Self {
        Self {
            keyboard,
            listeners: HashMap::new(),
            held: Vec::new(),
        }
    }

    /// All of them or none.
    fn register(&mut self, wanted: Vec<(Hotkey, Listener)>) -> bool {
        let mut added = Vec::new();
        for (hotkey, listener) in wanted {
            if self.listeners.contains_key(&hotkey) || !self.take(hotkey) {
                self.unregister(&added);
                return false;
            }
            self.listeners.insert(hotkey, listener);
            added.push(hotkey);
        }
        true
    }

    /// What is only ours until its key is up can stay ours.
    fn take(&mut self, hotkey: Hotkey) -> bool {
        if let Some(held) = self.holding(hotkey.key) {
            if let Some(at) = held.borrowed.iter().position(|other| *other == hotkey) {
                held.borrowed.swap_remove(at);
                return true;
            }
        }
        self.keyboard.take(hotkey)
    }

    fn unregister(&mut self, hotkeys: &[Hotkey]) {
        for hotkey in hotkeys {
            if self.listeners.remove(hotkey).is_none() {
                continue;
            }
            match self.holding(hotkey.key) {
                // Esc has just cancelled, and is still down.
                Some(held) => held.borrowed.push(*hotkey),
                None => self.keyboard.give_back(*hotkey),
            }
        }
    }

    fn holding(&mut self, key: u8) -> Option<&mut Held> {
        self.held.iter_mut().find(|held| held.pressed.key == key)
    }

    /// Windows says a hotkey was pressed, which can be the same press again.
    fn pressed(&mut self, hotkey: Hotkey) {
        if self.holding(hotkey.key).is_some() {
            return;
        }
        let Some(listener) = self.listeners.get(&hotkey) else {
            return;
        };
        listener(true);
        let borrowed = hotkey
            .smaller()
            .filter(|other| !self.listeners.contains_key(other) && self.keyboard.take(*other))
            .collect();
        self.held.push(Held {
            pressed: hotkey,
            borrowed,
        });
    }

    /// Looks which of the held keys are up by now.
    fn look(&mut self) {
        let keyboard = &self.keyboard;
        let (down, up) = mem::take(&mut self.held)
            .into_iter()
            .partition(|held| keyboard.is_down(held.pressed.key));
        self.held = down;
        for Held { pressed, borrowed } in up {
            for hotkey in borrowed {
                self.keyboard.give_back(hotkey);
            }
            if let Some(listener) = self.listeners.get(&pressed) {
                listener(false);
            }
        }
    }
}

enum Order {
    Register(Vec<(Hotkey, Listener)>, mpsc::Sender<bool>),
    Unregister(Vec<Hotkey>, mpsc::Sender<bool>),
}

/// The thread's work, for as long as YapYap runs.
fn serve(orders: mpsc::Receiver<Order>) {
    let mut hotkeys = Hotkeys::new(ThisThread);
    let mut message: MSG = unsafe { mem::zeroed() };
    loop {
        let patience = if hotkeys.held.is_empty() {
            INFINITE
        } else {
            LOOK_EVERY_MS
        };
        unsafe {
            MsgWaitForMultipleObjectsEx(0, ptr::null(), patience, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        while unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            if message.message == WM_HOTKEY {
                hotkeys.pressed(Hotkey::from_id(message.wParam));
            }
        }
        hotkeys.look();
        loop {
            let (done, answer) = match orders.try_recv() {
                Ok(Order::Register(wanted, answer)) => (hotkeys.register(wanted), answer),
                Ok(Order::Unregister(list, answer)) => {
                    hotkeys.unregister(&list);
                    (true, answer)
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            };
            let _ = answer.send(done);
        }
    }
}

struct Owner {
    orders: mpsc::Sender<Order>,
    thread: u32,
}

impl Owner {
    fn start() -> Result<Self, Box<dyn std::error::Error>> {
        let (orders, queue) = mpsc::channel();
        let (tell, told) = mpsc::channel();
        thread::Builder::new()
            .name("shortcuts".into())
            .spawn(move || {
                // Only a thread that has looked for messages can be sent any.
                let mut message: MSG = unsafe { mem::zeroed() };
                unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_NOREMOVE) };
                let _ = tell.send(unsafe { GetCurrentThreadId() });
                serve(queue);
            })?;
        let thread = told.recv()?;
        Ok(Self { orders, thread })
    }

    fn ask(&self, order: impl FnOnce(mpsc::Sender<bool>) -> Order) -> Result<(), String> {
        let (answer, answered) = mpsc::channel();
        self.orders.send(order(answer)).map_err(|_| UNAVAILABLE)?;
        unsafe { PostThreadMessageW(self.thread, WM_APP, 0, 0) };
        match answered.recv() {
            Ok(true) => Ok(()),
            _ => Err(UNAVAILABLE.into()),
        }
    }
}

fn parse(shortcut: &str) -> Result<(Shortcut, Hotkey), String> {
    let shortcut: Shortcut = shortcut.parse().map_err(|_| UNAVAILABLE)?;
    let hotkey = Hotkey::new(&shortcut).ok_or(UNAVAILABLE)?;
    Ok((shortcut, hotkey))
}

#[tauri::command(async)]
fn register(
    owner: State<'_, Owner>,
    shortcuts: Vec<String>,
    handler: Channel<ShortcutEvent>,
) -> Result<(), String> {
    let wanted = shortcuts
        .iter()
        .map(|text| {
            let (shortcut, hotkey) = parse(text)?;
            let handler = handler.clone();
            let listener: Listener = Box::new(move |down| {
                let _ = handler.send(ShortcutEvent {
                    shortcut: shortcut.into_string(),
                    id: shortcut.id(),
                    state: if down {
                        ShortcutState::Pressed
                    } else {
                        ShortcutState::Released
                    },
                });
            });
            Ok((hotkey, listener))
        })
        .collect::<Result<Vec<_>, String>>()?;
    owner.ask(|answer| Order::Register(wanted, answer))
}

#[tauri::command(async)]
fn unregister(owner: State<'_, Owner>, shortcuts: Vec<String>) -> Result<(), String> {
    let hotkeys = shortcuts
        .iter()
        .map(|text| parse(text).map(|(_, hotkey)| hotkey))
        .collect::<Result<Vec<_>, String>>()?;
    owner.ask(|answer| Order::Unregister(hotkeys, answer))
}

pub(crate) fn init() -> TauriPlugin<Wry> {
    Builder::new("global-shortcut")
        .invoke_handler(tauri::generate_handler![register, unregister])
        .setup(|app, _| {
            app.manage(Owner::start()?);
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Fake {
        taken: Vec<Hotkey>,
        elsewhere: Vec<Hotkey>,
        down: Vec<u8>,
    }
    impl Keyboard for Fake {
        fn take(&mut self, hotkey: Hotkey) -> bool {
            let free = !self.taken.contains(&hotkey) && !self.elsewhere.contains(&hotkey);
            if free {
                self.taken.push(hotkey);
            }
            free
        }
        fn give_back(&mut self, hotkey: Hotkey) {
            let before = self.taken.len();
            self.taken.retain(|other| *other != hotkey);
            assert_eq!(self.taken.len() + 1, before, "{hotkey:?} wasn't ours");
        }
        fn is_down(&self, key: u8) -> bool {
            self.down.contains(&key)
        }
    }

    fn hotkey(text: &str) -> Hotkey {
        parse(text).unwrap().1
    }
    fn hotkeys(list: &[&str]) -> Vec<Hotkey> {
        list.iter().map(|text| hotkey(text)).collect()
    }

    type Heard = Arc<Mutex<Vec<(String, bool)>>>;

    fn listen(heard: &Heard, text: &str) -> (Hotkey, Listener) {
        let (heard, name) = (heard.clone(), text.to_string());
        let listener = move |down| heard.lock().unwrap().push((name.clone(), down));
        (hotkey(text), Box::new(listener))
    }
    fn heard(heard: &Heard) -> Vec<(String, bool)> {
        mem::take(&mut *heard.lock().unwrap())
    }
    fn ours(hotkeys: &Hotkeys<Fake>, expected: &[&str]) {
        let mut taken = hotkeys.keyboard.taken.clone();
        let mut wanted: Vec<_> = expected.iter().map(|text| hotkey(text)).collect();
        taken.sort_by_key(|hotkey| hotkey.id());
        wanted.sort_by_key(|hotkey| hotkey.id());
        assert_eq!(taken, wanted);
    }

    #[test]
    fn a_held_key_stays_ours_until_it_is_up() {
        let log = Heard::default();
        let mut all = Hotkeys::new(Fake::default());
        assert!(all.register(vec![listen(&log, "Ctrl+Alt+D")]));
        ours(&all, &["Ctrl+Alt+D"]);

        all.keyboard.down.push(b'D');
        all.pressed(hotkey("Ctrl+Alt+D"));
        assert_eq!(heard(&log), [("Ctrl+Alt+D".into(), true)]);
        ours(&all, &["Ctrl+Alt+D", "Ctrl+D", "Alt+D", "D"]);

        // The same press again, then Alt is let go, then Ctrl.
        for repeat in ["Ctrl+Alt+D", "Ctrl+D", "D"] {
            all.pressed(hotkey(repeat));
            all.look();
        }
        assert_eq!(heard(&log), []);

        all.keyboard.down.clear();
        all.look();
        assert_eq!(heard(&log), [("Ctrl+Alt+D".into(), false)]);
        ours(&all, &["Ctrl+Alt+D"]);

        // The next press counts again.
        all.keyboard.down.push(b'D');
        all.pressed(hotkey("Ctrl+Alt+D"));
        assert_eq!(heard(&log), [("Ctrl+Alt+D".into(), true)]);
    }

    #[test]
    fn esc_cancels_while_the_shortcut_is_held_and_never_reaches_the_app_in_front() {
        let log = Heard::default();
        let mut all = Hotkeys::new(Fake::default());
        // Windows switches windows with this one.
        all.keyboard.elsewhere.push(hotkey("Alt+Escape"));
        assert!(all.register(vec![listen(&log, "Ctrl+Alt+D")]));
        all.keyboard.down.push(b'D');
        all.pressed(hotkey("Ctrl+Alt+D"));
        assert!(all.register(vec![listen(&log, "Escape")]));
        assert!(all.register(vec![listen(&log, "Ctrl+Alt+Escape")]));
        heard(&log);

        all.keyboard.down.push(0x1b);
        all.pressed(hotkey("Ctrl+Alt+Escape"));
        assert_eq!(heard(&log), [("Ctrl+Alt+Escape".into(), true)]);
        all.unregister(&hotkeys(&["Escape", "Ctrl+Alt+Escape"]));
        let held = ["Ctrl+Alt+D", "Ctrl+D", "Alt+D", "D"];
        let esc = ["Escape", "Ctrl+Escape", "Ctrl+Alt+Escape"];
        ours(&all, &[&held[..], &esc[..]].concat());

        all.keyboard.down.retain(|key| *key != 0x1b);
        all.look();
        assert_eq!(heard(&log), [], "nobody listens for Esc any more");
        ours(&all, &held);
        all.keyboard.down.clear();
        all.look();
        assert_eq!(heard(&log), [("Ctrl+Alt+D".into(), false)]);
        ours(&all, &["Ctrl+Alt+D"]);
    }

    #[test]
    fn esc_works_for_the_next_dictation_even_while_it_is_still_down() {
        let log = Heard::default();
        let mut all = Hotkeys::new(Fake::default());
        assert!(all.register(vec![listen(&log, "Escape")]));
        all.keyboard.down.push(0x1b);
        all.pressed(hotkey("Escape"));
        all.unregister(&hotkeys(&["Escape"]));
        assert!(all.register(vec![listen(&log, "Escape")]));
        all.keyboard.down.clear();
        all.look();
        ours(&all, &["Escape"]);
        heard(&log);
        all.pressed(hotkey("Escape"));
        assert_eq!(heard(&log), [("Escape".into(), true)]);
    }

    #[test]
    fn what_another_app_has_is_refused_as_a_whole() {
        let log = Heard::default();
        let mut all = Hotkeys::new(Fake::default());
        all.keyboard.elsewhere.push(hotkey("Ctrl+Shift+V"));
        assert!(!all.register(vec![
            listen(&log, "Ctrl+Alt+D"),
            listen(&log, "Ctrl+Shift+V")
        ]));
        ours(&all, &[]);
        assert!(all.register(vec![listen(&log, "Ctrl+Alt+D")]));
        assert!(!all.register(vec![listen(&log, "Ctrl+Alt+D")]));
        ours(&all, &["Ctrl+Alt+D"]);
        // Never registered, so there is nothing to give back.
        all.unregister(&hotkeys(&["Ctrl+Shift+V"]));
        all.unregister(&hotkeys(&["Ctrl+Alt+D"]));
        ours(&all, &[]);
        all.pressed(hotkey("Ctrl+Alt+D"));
        assert_eq!(heard(&log), []);
    }

    #[test]
    fn every_key_a_shortcut_can_have_is_known_to_windows() {
        for (text, modifiers, key) in [
            ("Ctrl+Alt+D", MOD_CONTROL | MOD_ALT, 0x44),
            ("Alt+Z", MOD_ALT, 0x5a),
            ("Ctrl+Shift+1", MOD_CONTROL | MOD_SHIFT, 0x31),
            ("Super+F1", MOD_WIN, 0x70),
            ("Ctrl+Alt+F8", MOD_CONTROL | MOD_ALT, 0x77),
            ("Alt+F24", MOD_ALT, 0x87),
            ("Ctrl+PageDown", MOD_CONTROL, 0x22),
            ("Escape", 0, 0x1b),
        ] {
            let hotkey = hotkey(text);
            assert_eq!(
                (u32::from(hotkey.modifiers), hotkey.key),
                (modifiers, key),
                "{text}"
            );
            assert_eq!(Hotkey::from_id(hotkey.id() as usize), hotkey);
        }
        // As in acceptableShortcut in src/shortcuts.ts.
        let named = "Space Up Down Left Right Home End PageUp PageDown Insert Delete";
        let printed = ('A'..='Z').chain('0'..='9').map(String::from);
        let functions = (1..=24).map(|number| format!("F{number}"));
        let mut known: Vec<_> = printed
            .chain(functions)
            .chain(named.split(' ').map(String::from))
            .map(|key| parse(&format!("Ctrl+{key}")).expect(&key).1.key)
            .collect();
        known.sort_unstable();
        known.dedup();
        assert_eq!(known.len(), 26 + 10 + 24 + 11);
        assert!(parse("Ctrl+Backquote").is_err());
        assert!(parse("Hyper+Nothing").is_err());
    }
}

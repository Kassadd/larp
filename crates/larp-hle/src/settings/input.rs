//! Routes input to the active overlay without mixing its state with F10 settings.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use super::menu::{self, BACK, TOGGLE, Swallow};
use super::mod_list::Screen;

static REQUESTED: AtomicBool = AtomicBool::new(false);
static OPEN: AtomicBool = AtomicBool::new(false);
static INPUT: Mutex<Input> = Mutex::new(Input { screen: None, held: 0, swallow: None, pad: false });

pub(super) fn request_mods() {
    REQUESTED.store(true, Ordering::Release);
}

pub fn is_open() -> bool {
    menu::is_open() || OPEN.load(Ordering::Relaxed)
}

pub fn from_pad(pad: bool) {
    INPUT.lock().unwrap_or_else(|e| e.into_inner()).pad = pad;
    menu::from_pad(pad);
}

#[derive(Default)]
struct Input {
    screen: Option<Screen>,
    held: u32,
    swallow: Option<Swallow>,
    pad: bool,
}

pub fn input_with_state(held: u32, buttons: u32, keys: &[u8]) -> bool {
    let mut input = INPUT.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let was_settings = menu::is_open();
    let consumed = menu::input_with_state(
        if input.screen.is_some() && !was_settings { held & TOGGLE } else { held },
        buttons,
        keys,
    );
    let settings = menu::is_open();
    let requested = REQUESTED.swap(false, Ordering::AcqRel);
    let pressed = held & !std::mem::replace(&mut input.held, held);
    if settings {
        return true;
    }
    if was_settings && input.screen.is_some() {
        // F10 owns the closing poll. Suppress a held Back/confirm when Mods resumes.
        input.swallow = Some(Swallow::start(held, buttons, keys, now));
        if let Some(screen) = input.screen.as_mut() { screen.defer_rescan(); }
        render(&input);
        return true;
    }
    if requested && input.screen.is_none() {
        input.screen = Some(Screen::open());
        input.swallow = Some(Swallow::start(held, buttons, keys, now));
        OPEN.store(true, Ordering::Relaxed);
        render(&input);
        return true;
    }
    if input.swallow.as_ref().is_some_and(|swallow| swallow.active(held, buttons, keys, now)) {
        return true;
    }
    input.swallow = None;
    let Some(screen) = input.screen.as_mut() else { return consumed };
    if pressed & BACK != 0 {
        input.screen = None;
        OPEN.store(false, Ordering::Relaxed);
        larp_gpu::overlay::set_hide_title_interface(false);
        larp_gpu::overlay::hide();
        input.swallow = Some(Swallow::start(held, buttons, keys, now));
    } else {
        let act = pressed & !TOGGLE;
        if act != 0 { screen.act(act); }
        if screen.tick(now) || act != 0 {
            render(&input);
        }
    }
    true
}

fn render(input: &Input) {
    if let Some(screen) = &input.screen {
        larp_gpu::overlay::set_hide_title_interface(true);
        screen.show(input.pad);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f10_overlays_mods_and_held_back_does_not_close_both() {
        // F10 and Mods use process globals. Do not replace them in the parallel test harness.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "settings::input::tests::f10_and_mods_child"])
            .output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("1 passed; 0 failed"), "{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    }

    #[test]
    #[ignore = "run in its own process by f10_overlays_mods_and_held_back_does_not_close_both"]
    fn f10_and_mods_child() {
        let path = std::env::temp_dir().join(format!("larp-mods-input-{}.ini", std::process::id()));
        super::super::load(path.clone());
        request_mods();
        assert!(input_with_state(0, 0, &[]));
        assert!(is_open() && !menu::is_open());
        assert!(input_with_state(TOGGLE, 0, &[0x79]));
        assert!(menu::is_open());
        assert!(input_with_state(TOGGLE, 0, &[0x79]));
        assert!(menu::is_open());
        input_with_state(0, 0, &[]);
        input_with_state(BACK, 0, &[0x1b]);
        assert!(is_open() && !menu::is_open());
        input_with_state(BACK, 0, &[0x1b]);
        assert!(is_open());
        input_with_state(0, 0, &[]);
        input_with_state(BACK, 0, &[0x1b]);
        assert!(!is_open());
        input_with_state(0, 0, &[]);
        *super::super::state() = None;
        std::fs::remove_file(path).unwrap();
    }
}

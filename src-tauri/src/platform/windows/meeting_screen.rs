//! The Windows adapter of `MeetingScreen`. A program here may list the windows of the others with their titles and take the
//! pictures of one, so the app finds the window of the call by itself, as on the Mac, and asks the person nothing.
//!
//! One thread works for each session. It looks for the window every two seconds and takes a picture each second while the
//! window changes. The pictures stay in its memory (`window_pictures`), and no title leaves it but the name of the meeting.

mod capture;
mod title;
mod words;

use super::{com::Com, processes};
use crate::platform::{
    meeting_screen::{Command, Event, Layout, MeetingScreen, Message, ScreenModels, ScreenSession},
    window_pictures::{self, Pictures},
    Code,
};
use capture::Capture;
use std::{
    collections::{BTreeSet, HashMap},
    sync::{
        mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    core::BOOL,
    Win32::{
        Foundation::{HWND, LPARAM},
        Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWM_CLOAKED_SHELL},
        UI::{
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                EnumWindows, GetWindowLongW, GetWindowPlacement, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE, WINDOWPLACEMENT,
                WS_EX_TOOLWINDOW,
            },
        },
    },
};

const FAILED: Code = "meetingScreenFailed";
/// Messages that wait for the caller. While they are full, pictures are left out.
const QUEUE: usize = 8;
/// A picture of the window is taken this often, when it changed.
const PICTURE_EVERY: Duration = Duration::from_secs(1);
/// The window is looked for again this often, so one that opens or closes is followed.
const WINDOW_EVERY: Duration = Duration::from_secs(2);
/// How long a reading waits for a picture newer than the ones that waited for it. A window that changes has one at once.
const FRESH: Duration = Duration::from_millis(150);
/// The smallest window that counts, in points.
const SMALLEST: (f64, f64) = (300.0, 200.0);

pub fn adapter() -> Arc<dyn MeetingScreen> {
    Arc::new(Desktop)
}

struct Desktop;

impl MeetingScreen for Desktop {
    fn open(&self, models: Option<ScreenModels>) -> Result<Box<dyn ScreenSession>, Code> {
        let (out, messages) = sync_channel(QUEUE);
        let (orders, inbox) = channel();
        let start = move || {
            let _com = Com::start();
            Worker { pictures: Pictures::new(models, out.clone()), out, watch: None }.run(&inbox);
        };
        thread::Builder::new().name("meeting-window".into()).spawn(start).map_err(|_| FAILED)?;
        Ok(Box::new(Session { orders, messages: Mutex::new(messages) }))
    }
}

/// Its end drops the orders, and the thread ends with them.
struct Session {
    orders: Sender<Command>,
    messages: Mutex<Receiver<Message>>,
}

impl ScreenSession for Session {
    fn send(&self, command: Command) -> Result<(), Code> {
        self.orders.send(command).map_err(|_| FAILED)
    }

    fn receive(&self, wait: Duration) -> Option<Message> {
        match self.messages.lock().ok()?.recv_timeout(wait) {
            Ok(message) => Some(message),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Message::Ended),
        }
    }
}

/// A window of the programs that are watched. Its size is in points.
#[derive(Clone, Debug)]
struct Seen {
    window: isize,
    app: String,
    title: String,
    size: (f64, f64),
    /// It is on this desktop and not minimized.
    shown: bool,
}

/// What the caller was told about the calls that are open.
#[derive(Clone, Debug, PartialEq)]
struct Call {
    open: bool,
    title: Option<String>,
    windows: Vec<String>,
}

/// The window of the call, the largest one when there are several, and what the windows say of their calls.
fn find(windows: &[Seen], browsers: &[String]) -> (Option<(isize, Layout)>, Call) {
    let calls: Vec<(&Seen, Layout)> = windows
        .iter()
        .filter(|seen| seen.size.0 >= SMALLEST.0 && seen.size.1 >= SMALLEST.1)
        .filter_map(|seen| title::layout(&seen.app, &seen.title, seen.size, browsers).map(|layout| (seen, layout)))
        .collect();
    let area = |seen: &Seen| seen.size.0 * seen.size.1;
    let found = calls.iter().filter(|(seen, _)| seen.shown).max_by(|(a, _), (b, _)| area(a).total_cmp(&area(b)));
    // The window of a program is open while its call is. A browser keeps its own, so only the one on screen counts.
    let (programs, pages): (Vec<_>, Vec<_>) = calls.iter().partition(|(seen, _)| title::is_call_program(&seen.app, browsers));
    let open = !programs.is_empty();
    let count: Vec<_> = if open { programs } else { pages.into_iter().filter(|(seen, _)| seen.shown).collect() };
    let named = if open { count.first() } else { found };
    let keys: BTreeSet<String> = count.iter().filter_map(|(seen, layout)| title::key(*layout, &seen.title)).collect();
    let call = Call { open, title: named.and_then(|(seen, layout)| title::name(*layout, &seen.title)), windows: keys.into_iter().collect() };
    (found.map(|(seen, layout)| (seen.window, *layout)), call)
}

/// The windows of these programs, minimized and on other desktops too.
fn windows_of(apps: &[String]) -> Vec<Seen> {
    unsafe extern "system" fn each(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the list that `windows_of` gave to this very call.
        unsafe { (*(found as *mut Vec<HWND>)).push(window) };
        1
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback runs only during this call, while the list is alive.
    unsafe { EnumWindows(Some(each), (&raw mut all) as LPARAM) };
    // A program has many windows, and asking for its name opens it.
    let mut names: HashMap<u32, Option<String>> = HashMap::new();
    all.into_iter().filter_map(|window| describe(window, apps, &mut names)).collect()
}

fn describe(window: HWND, apps: &[String], names: &mut HashMap<u32, Option<String>>) -> Option<Seen> {
    let (mut hidden, mut pid, mut letters) = (0u32, 0, [0u16; 512]);
    // SAFETY: each buffer has the size that its call is told, and a window that is gone makes the calls fail.
    let length = unsafe {
        if IsWindowVisible(window) == 0 || GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 {
            return None;
        }
        DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&raw mut hidden).cast(), size_of::<u32>() as u32);
        GetWindowThreadProcessId(window, &mut pid);
        GetWindowTextW(window, letters.as_mut_ptr(), letters.len() as i32)
    };
    // Hidden by the desktop means that it is on another one. A program that hides a window has none.
    if length <= 0 || (hidden != 0 && hidden != DWM_CLOAKED_SHELL) {
        return None;
    }
    let app = names.entry(pid).or_insert_with(|| Some(processes::program(pid)?.file_stem()?.to_string_lossy().into_owned())).clone()?;
    if !apps.contains(&app) {
        return None;
    }
    // SAFETY: the structs are plain data of the size they say, and the calls only fill them.
    let (minimized, rect, dpi) = unsafe {
        let mut placed: WINDOWPLACEMENT = std::mem::zeroed();
        placed.length = size_of::<WINDOWPLACEMENT>() as u32;
        let mut rect = std::mem::zeroed();
        let minimized = IsIconic(window) != 0;
        // A minimized window has no place on the screen, and keeps the one that it goes back to.
        let known = if minimized { GetWindowPlacement(window, &mut placed) } else { GetWindowRect(window, &mut rect) };
        if known == 0 {
            return None;
        }
        (minimized, if minimized { placed.rcNormalPosition } else { rect }, GetDpiForWindow(window).max(96))
    };
    let points = |pixels: i32| f64::from(pixels) * 96.0 / f64::from(dpi);
    Some(Seen {
        window: window as isize,
        app,
        title: String::from_utf16_lossy(&letters[..length as usize]),
        size: (points(rect.right - rect.left), points(rect.bottom - rect.top)),
        shown: !minimized && hidden == 0,
    })
}

struct Watch {
    apps: Vec<String>,
    browsers: Vec<String>,
    pictures: bool,
    window: Option<(isize, Layout, Capture)>,
    call: Option<Call>,
    looked: Instant,
}

struct Worker {
    pictures: Pictures,
    out: SyncSender<Message>,
    watch: Option<Watch>,
}

/// The caller is gone.
struct Over;

fn went(sent: bool) -> Result<(), Over> {
    sent.then_some(()).ok_or(Over)
}

impl Worker {
    fn run(mut self, inbox: &Receiver<Command>) {
        if self.say(Event::Ready).is_err() {
            return;
        }
        let mut next = Instant::now();
        loop {
            let order = if self.watch.is_some() { inbox.recv_timeout(next.saturating_duration_since(Instant::now())) } else { inbox.recv().map_err(|_| RecvTimeoutError::Disconnected) };
            let went = match order {
                Ok(command) => {
                    if matches!(command, Command::Watch { .. }) {
                        next = Instant::now() + PICTURE_EVERY;
                    }
                    self.obey(command)
                }
                Err(RecvTimeoutError::Timeout) => {
                    next = Instant::now() + PICTURE_EVERY;
                    self.turn()
                }
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if went.is_err() {
                return;
            }
        }
    }

    fn say(&self, event: Event) -> Result<(), Over> {
        went(self.out.send(Message::Event(event)).is_ok())
    }

    fn obey(&mut self, command: Command) -> Result<(), Over> {
        match command {
            Command::Watch { apps, browsers, pictures } => {
                self.pictures.forget();
                self.watch = Some(Watch { apps, browsers, pictures, window: None, call: None, looked: Instant::now() });
                self.look()
            }
            Command::Read => self.read(),
            Command::Analyze { frame } => went(self.pictures.analyze(frame)),
            Command::Screen { frame, rect } => went(self.pictures.screen(frame, rect)),
            Command::Keep { frame, rect } => went(self.pictures.keep(frame, rect)),
            Command::Stop => {
                self.watch = None;
                self.pictures.forget();
                Ok(())
            }
        }
    }

    fn turn(&mut self) -> Result<(), Over> {
        if self.watch.as_ref().is_some_and(|watch| watch.looked.elapsed() >= WINDOW_EVERY) {
            self.look()?;
        }
        self.take();
        Ok(())
    }

    /// Looks for the window of the call, and follows it when it is another one.
    fn look(&mut self) -> Result<(), Over> {
        let Some(watch) = &mut self.watch else { return Ok(()) };
        watch.looked = Instant::now();
        let (found, call) = find(&windows_of(&watch.apps), &watch.browsers);
        let mut events = Vec::new();
        if watch.call.as_ref() != Some(&call) {
            let Call { open, title, windows } = call.clone();
            watch.call = Some(call);
            events.push(Event::Call { open, title, windows });
        }
        if watch.window.as_ref().map(|(window, layout, _)| (*window, *layout)) != found {
            watch.window = None;
            self.pictures.forget();
            match found.map(|(window, layout)| (window, layout, Capture::of(window))) {
                Some((window, layout, Ok(capture))) => {
                    watch.window = Some((window, layout, capture));
                    events.push(Event::Window(layout));
                }
                // It may have closed since it was seen.
                Some((window, ..)) if !is_open(window) => events.push(Event::NoWindow),
                Some(_) => {
                    self.watch = None;
                    events.push(Event::Failed(FAILED));
                }
                None => events.push(Event::NoWindow),
            }
        }
        events.into_iter().try_for_each(|event| self.say(event))
    }

    /// Takes the picture of the window, if it changed.
    fn take(&mut self) {
        let Some(Watch { window: Some((_, _, capture)), pictures, .. }) = &mut self.watch else { return };
        if let Some(image) = capture.next() {
            self.pictures.add(image, *pictures);
        }
    }

    /// The name on the tile that the program marks. Nothing of the picture is kept for it.
    fn read(&mut self) -> Result<(), Over> {
        // What waited may be as old as the last turn, and the mark goes from one person to the next meanwhile.
        self.take();
        thread::sleep(FRESH);
        self.take();
        let layout = self.watch.as_ref().and_then(|watch| watch.window.as_ref()).map(|(_, layout, _)| *layout);
        let Some((layout, window)) = layout.zip(self.pictures.newest()) else { return Ok(()) };
        went(self.out.send(Message::Look(window_pictures::speaker(window, layout, words::read))).is_ok())
    }
}

fn is_open(window: isize) -> bool {
    // SAFETY: the call takes any value and says whether it is a window.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(window as HWND) != 0 }
}

#[cfg(test)]
mod tests;

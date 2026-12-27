use super::*;
use crate::platform::meeting_screen::{Look, Rect};
use windows_sys::Win32::{
    Foundation::{COLORREF, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{
        BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, SelectObject, SetBkMode, SetTextColor, UpdateWindow, CLEARTYPE_QUALITY,
        DT_LEFT, FW_NORMAL, PAINTSTRUCT, TRANSPARENT,
    },
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW, RegisterClassW, SetWindowPos, SetWindowTextW, ShowWindow, HWND_BOTTOM, MSG, PM_REMOVE, SWP_NOACTIVATE,
        SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW,
    },
};
use std::{
    ptr::null_mut,
    sync::atomic::{AtomicU32, Ordering},
};

fn seen(window: isize, app: &str, title: &str, size: (f64, f64), shown: bool) -> Seen {
    Seen { window, app: app.into(), title: title.into(), size, shown }
}

fn browsers() -> Vec<String> {
    vec!["chrome".into(), "msedge".into()]
}

#[test]
fn the_largest_call_on_screen_is_watched_and_a_minimized_one_is_still_open() {
    let windows = [
        seen(1, "ms-teams", "Chat | Ana | Microsoft Teams", (1600.0, 900.0), true),
        seen(2, "ms-teams", "Weekly sync | Microsoft Teams", (900.0, 600.0), true),
        seen(3, "ms-teams", "Budget | Microsoft Teams", (1200.0, 800.0), true),
    ];
    let (found, call) = find(&windows, &browsers());
    assert_eq!(found, Some((3, Layout::Teams)));
    assert_eq!(call, Call { open: true, title: Some("Weekly sync".into()), windows: vec!["Budget".into(), "Weekly sync".into()] });
    let (found, call) = find(&[seen(2, "ms-teams", "Weekly sync | Microsoft Teams", (900.0, 600.0), false)], &browsers());
    assert_eq!((found, call.open, call.title.as_deref()), (None, true, Some("Weekly sync")));
}

#[test]
fn a_page_of_a_browser_never_says_that_a_call_is_open() {
    let page = |shown| [seen(5, "chrome", "Meet - abc-defg-hij - Google Chrome", (1200.0, 800.0), shown)];
    let (found, call) = find(&page(true), &browsers());
    assert_eq!((found, call), (Some((5, Layout::Meet)), Call { open: false, title: None, windows: vec!["abc-defg-hij".into()] }));
    assert_eq!(find(&page(false), &browsers()), (None, Call { open: false, title: None, windows: Vec::new() }));
    assert_eq!(find(&[seen(5, "Zoom", "Zoom Meeting", (200.0, 100.0), true)], &browsers()).0, None, "too small");
}

/// Which of the two tiles of the test window has the mark.
static SPEAKER: AtomicU32 = AtomicU32::new(0);
const NAMES: [&str; 2] = ["Laura Méndez", "Peter Stone"];
/// The mark of Meet, `#1a73e8`, as Windows writes a color.
const MARK: COLORREF = 0x00e8731a;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

unsafe extern "system" fn paint(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message != WM_PAINT {
        return DefWindowProcW(window, message, w, l);
    }
    let mut painting: PAINTSTRUCT = std::mem::zeroed();
    let canvas = BeginPaint(window, &mut painting);
    let fill = |left, top, right, bottom, color| {
        let brush = CreateSolidBrush(color);
        FillRect(canvas, &RECT { left, top, right, bottom }, brush);
        DeleteObject(brush);
    };
    fill(0, 0, 4000, 4000, 0x00242120);
    let font = CreateFontW(-15, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, 0, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide("Segoe UI").as_ptr());
    let before = SelectObject(canvas, font);
    SetBkMode(canvas, TRANSPARENT as i32);
    SetTextColor(canvas, 0x00ffffff);
    for (at, name) in (0..).zip(NAMES) {
        let left = 40 + at * 460;
        if SPEAKER.load(Ordering::SeqCst) == at as u32 {
            fill(left - 4, 96, left + 424, 344, MARK);
        }
        fill(left, 100, left + 420, 340, 0x00433f3c);
        let mut place = RECT { left: left + 14, top: 310, right: left + 400, bottom: 338 };
        DrawTextW(canvas, wide(name).as_ptr(), -1, &mut place, DT_LEFT);
    }
    SelectObject(canvas, before);
    DeleteObject(font);
    EndPaint(window, &painting);
    0
}

/// A window with two tiles, behind all others, that runs in the thread of the test.
struct Room(HWND);

impl Room {
    fn open(title: &str) -> Self {
        // SAFETY: the texts outlive the calls, and the window belongs to this thread until it is dropped.
        unsafe {
            let class = wide("lazy-worker-test-call");
            let kind = WNDCLASSW { lpfnWndProc: Some(paint), lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
            RegisterClassW(&kind);
            let window = CreateWindowExW(WS_EX_NOACTIVATE, class.as_ptr(), wide(title).as_ptr(), WS_OVERLAPPEDWINDOW, 60, 60, 980, 520, null_mut(), null_mut(), null_mut(), null_mut());
            assert!(!window.is_null());
            SetWindowPos(window, HWND_BOTTOM, 60, 60, 980, 520, SWP_NOACTIVATE);
            ShowWindow(window, SW_SHOWNOACTIVATE);
            SetWindowPos(window, HWND_BOTTOM, 60, 60, 980, 520, SWP_NOACTIVATE);
            UpdateWindow(window);
            Self(window)
        }
    }

    fn speaks(&self, who: u32) {
        SPEAKER.store(who, Ordering::SeqCst);
        // SAFETY: the window is open.
        unsafe { InvalidateRect(self.0, null_mut(), 0) };
    }

    /// The next message that `wanted` takes, while the window goes on.
    #[track_caller]
    fn next<T>(&self, session: &dyn ScreenSession, wanted: impl Fn(Message) -> Option<T>) -> T {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            // SAFETY: the message outlives the calls.
            unsafe {
                let mut message: MSG = std::mem::zeroed();
                while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&message);
                }
            }
            if let Some(found) = session.receive(Duration::from_millis(10)).and_then(&wanted) {
                return found;
            }
        }
        panic!("no answer");
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        // SAFETY: the window belongs to this thread.
        unsafe { DestroyWindow(self.0) };
    }
}

/// The whole adapter over a window of this test: found by its title, its pictures, the name on the marked tile, and its end.
#[test]
#[ignore = "opens a window on the desktop of the person, behind the others"]
fn the_window_of_a_call_is_found_read_and_let_go() {
    let me = std::env::current_exe().unwrap().file_stem().unwrap().to_string_lossy().into_owned();
    let room = Room::open("Meet - abc-defg-hij - Test Browser");
    let session = adapter().open(None).unwrap();
    session.send(Command::Watch { apps: vec![me.clone()], browsers: vec![me], pictures: true }).unwrap();
    let event = |message| if let Message::Event(event) = message { Some(event) } else { None };
    assert_eq!(room.next(&*session, event), Event::Ready);
    assert_eq!(room.next(&*session, event), Event::Call { open: false, title: None, windows: vec!["abc-defg-hij".into()] });
    assert_eq!(room.next(&*session, event), Event::Window(Layout::Meet));
    let thumb = room.next(&*session, |message| if let Message::Frame(thumb) = message { Some(thumb) } else { None });
    assert_eq!((thumb.width, thumb.rgba.len()), (384, (thumb.width * thumb.height * 4) as usize));
    let look = |who: u32| {
        room.speaks(who);
        // The window paints itself before the reading.
        room.next(&*session, |message| matches!(message, Message::Frame(_)).then_some(()));
        session.send(Command::Read).unwrap();
        let started = Instant::now();
        let look: Look = room.next(&*session, |message| if let Message::Look(look) = message { Some(look) } else { None });
        eprintln!("{:.0?}: {look:?}", started.elapsed());
        look
    };
    for who in [1, 0] {
        let look = look(who);
        let tile = look.highlight.expect("the marked tile");
        assert_eq!(tile.x > 0.4, who == 1, "{tile:?}");
        assert!(look.texts.iter().any(|line| line.text == NAMES[who as usize] && tile.contains(line.rect.center().0, line.rect.center().1)), "{:?}", look.texts);
    }
    // A cut of the newest frame, and then a window that changes its size.
    room.speaks(1);
    let frame = room.next(&*session, |message| if let Message::Frame(thumb) = message { Some(thumb.frame) } else { None });
    session.send(Command::Screen { frame, rect: Rect::new(0.0, 0.0, 0.5, 0.5) }).unwrap();
    assert_eq!(room.next(&*session, event), Event::Faces { frame, scores: None }, "no model, no answer");
    session.send(Command::Keep { frame, rect: Rect::new(0.0, 0.0, 0.5, 0.5) }).unwrap();
    let kept = room.next(&*session, |message| if let Message::Picture(picture) = message { Some(picture) } else { None });
    assert!(kept.frame == frame && kept.width > 400 && kept.height > 200, "{}x{}", kept.width, kept.height);
    // SAFETY: the window is open, and the title outlives the call.
    unsafe { SetWindowPos(room.0, HWND_BOTTOM, 60, 60, 1200, 700, SWP_NOACTIVATE) };
    let wider = room.next(&*session, |message| if let Message::Frame(thumb) = message { Some(thumb) } else { None });
    eprintln!("{}x{} after {}x{}", wider.width, wider.height, thumb.width, thumb.height);
    assert_ne!((wider.width, wider.height), (thumb.width, thumb.height));
    unsafe { ShowWindow(room.0, SW_SHOWMINNOACTIVE) };
    assert_eq!(room.next(&*session, event), Event::Call { open: false, title: None, windows: Vec::new() });
    assert_eq!(room.next(&*session, event), Event::NoWindow);
    unsafe { ShowWindow(room.0, SW_SHOWNOACTIVATE) };
    unsafe { SetWindowTextW(room.0, wide("Inbox - Test Browser").as_ptr()) };
    thread::sleep(Duration::from_millis(100));
    session.send(Command::Stop).unwrap();
}

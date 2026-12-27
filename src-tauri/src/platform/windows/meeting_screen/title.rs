//! Which call a window shows, from its title: the rules of the Mac (`native/capture/Classify.swift`), with the names that the
//! programs have on Windows and what Edge adds to a title. A title is read here and goes no further, except the name of the
//! meeting (the vault keeps it).

use crate::platform::{
    call_titles::{plain, TEAMS_SECTIONS},
    meeting_screen::Layout,
};

/// Words that say a window of Zoom is a meeting (and not its home window with the chat and the contacts), in the languages
/// of Zoom's interface.
const ZOOM_MEETING: &[&str] = &[
    "meeting", "webinar", "reunion", "seminario", "reunião", "besprechung", "riunione", "vergadering", "spotkanie", "toplantı", "встреча", "собрание", "会议", "會議",
    "会議", "ミーティング", "회의", "미팅",
];
/// Pages that are never a call, whatever else their title says.
const OTHER_PAGES: &[&str] = &["youtube", "google docs", "google sheets", "google slides", "google drive", "gmail", "google calendar", "wikipedia", "notion", "github"];
/// The longest name of a meeting, in characters.
const LONGEST_NAME: usize = 120;
/// The smallest window of a Teams call, in points: a stage fits in it.
const TEAMS_STAGE: (f64, f64) = (480.0, 320.0);

fn is_program(app: &str, id: &str) -> bool {
    app == id || app.strip_prefix(id).is_some_and(|rest| rest.starts_with('.'))
}

fn one_of(app: &str, ids: &[String]) -> bool {
    ids.iter().any(|id| is_program(app, id))
}

/// Whether the title of a Teams window is a call, and not the main window (`Chat | Ana | Microsoft Teams`) or a loading
/// screen. A call window is titled by its meeting (`Weekly sync | Microsoft Teams`).
fn is_teams_call(title: &str) -> bool {
    let text = plain(title);
    let first = text.trim().split(" | ").next().unwrap_or_default().trim();
    !first.is_empty() && first != "microsoft teams" && !TEAMS_SECTIONS.contains(&first)
}

/// Meet titles its page `Meet - abc-defg-hij` or `Meet - Event name`.
fn is_meet_page(text: &str) -> bool {
    (text.starts_with("meet -") || text.starts_with("meet:")) && !OTHER_PAGES.iter().any(|page| text.contains(page))
}

/// The call that a window shows, if it is one. `browsers` are the programs that are browsers: only a page that is a
/// meeting counts there. The size is in points.
pub fn layout(app: &str, title: &str, (width, height): (f64, f64), browsers: &[String]) -> Option<Layout> {
    let text = plain(title).trim().to_owned();
    let teams = || (width >= TEAMS_STAGE.0 && height >= TEAMS_STAGE.1 && is_teams_call(title)).then_some(Layout::Teams);
    let zoom = ZOOM_MEETING.iter().any(|word| text.contains(word));
    if is_program(app, "Zoom") {
        return zoom.then_some(Layout::Zoom);
    }
    if is_program(app, "ms-teams") || is_program(app, "Teams") {
        return teams();
    }
    if !one_of(app, browsers) {
        return None;
    }
    if is_meet_page(&text) {
        Some(Layout::Meet)
    } else if text.contains("microsoft teams") {
        teams()
    } else {
        (zoom && text.contains("zoom") && !OTHER_PAGES.iter().any(|page| text.contains(page))).then_some(Layout::Zoom)
    }
}

/// Whether the program is a call program and not a browser. A browser keeps its window when the call ends, so only the
/// window of a program tells that the call is over.
pub fn is_call_program(app: &str, browsers: &[String]) -> bool {
    !one_of(app, browsers)
}

/// `abc-defg-hij`.
fn is_room(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 3 && parts.iter().zip([3, 4, 3]).all(|(part, long)| part.len() == long && part.bytes().all(|letter| letter.is_ascii_lowercase()))
}

/// The name of a page without what Edge says of its other tabs: `Planning and 2 more pages`.
fn without_other_tabs(name: &str) -> &str {
    let words: Vec<&str> = name.split(' ').collect();
    let number = |word: &str| !word.is_empty() && word.bytes().all(|digit| digit.is_ascii_digit());
    let more = match words.as_slice() {
        [.., and, count, more, _] if (*and == "and" && *more == "more") && number(count) => true,
        [.., and, count, _, more] if (*and == "y" && more.starts_with("más")) && number(count) => true,
        _ => false,
    };
    let length = if more { words[..words.len() - 4].join(" ").len() } else { name.len() };
    &name[..length]
}

/// The name of the meeting in the title of a call window, or none when the title holds none: Teams
/// `Weekly sync | Microsoft Teams`, Meet `Meet - Event name` (never its room), and Zoom none (it only says "Zoom Meeting").
pub fn name(layout: Layout, title: &str) -> Option<String> {
    let text: String = title.chars().filter(|c| !c.is_control()).map(|c| if matches!(c, '–' | '—') { '-' } else { c }).collect();
    let name = match layout {
        // A browser may add ` - Microsoft Teams - Chrome` to the bare name.
        Layout::Teams => match text.split_once(" | ") {
            Some((name, _)) => name,
            None => text.to_ascii_lowercase().find(" - microsoft teams").map_or(text.as_str(), |at| &text[..at]),
        },
        Layout::Meet => {
            let mut parts = text.split(" - ");
            let page = parts.next().filter(|page| page.trim().eq_ignore_ascii_case("meet"));
            without_other_tabs(page.and(parts.next())?)
        }
        Layout::Zoom | Layout::Other => return None,
    };
    let (name, same) = (name.trim(), plain(name).trim().to_owned());
    // What is left may be the program and not a meeting (`Microsoft Teams - Google Chrome` while it loads).
    let named = !name.is_empty() && !same.starts_with("microsoft teams") && !TEAMS_SECTIONS.contains(&same.as_str()) && !(layout == Layout::Meet && is_room(name));
    named.then(|| name.chars().take(LONGEST_NAME).collect())
}

/// What tells the window of one meeting from another of the same program: its name, or the room of a Meet page with no name.
pub fn key(layout: Layout, title: &str) -> Option<String> {
    name(layout, title).or_else(|| {
        let room = title.split(|c: char| !c.is_ascii_lowercase() && c != '-').map(|part| part.trim_matches('-')).find(|part| is_room(part));
        room.filter(|_| layout == Layout::Meet).map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browsers() -> Vec<String> {
        ["chrome", "firefox", "msedge", "brave", "Arc"].map(str::to_owned).to_vec()
    }

    #[test]
    fn a_window_is_a_call_only_when_its_title_says_so() {
        let large = (1440.0, 900.0);
        for (app, title, size, expected) in [
            ("Zoom", "Zoom Meeting", large, Some(Layout::Zoom)),
            ("Zoom", "Reunión de Zoom", large, Some(Layout::Zoom)),
            ("Zoom", "Zoom Workplace", large, None),
            ("ms-teams", "Weekly sync | Microsoft Teams", large, Some(Layout::Teams)),
            ("ms-teams", "Sincronización semanal | Microsoft Teams", large, Some(Layout::Teams)),
            ("ms-teams", "Chat | Pedro Ruiz | Microsoft Teams", large, None),
            ("ms-teams", "Calendario | Microsoft Teams", large, None),
            ("ms-teams", "Microsoft Teams", large, None),
            ("ms-teams", "Weekly sync | Microsoft Teams", (320.0, 200.0), None),
            ("ms-teams", "", large, None),
            ("Teams", "Meeting with Laura | Microsoft Teams", large, Some(Layout::Teams)),
            ("chrome", "Meet - abc-defg-hij - Google Chrome", large, Some(Layout::Meet)),
            ("msedge", "Meet – abc-defg-hij and 3 more pages - Personal - Microsoft\u{200b} Edge", large, Some(Layout::Meet)),
            ("firefox", "Meet - abc-defg-hij — Mozilla Firefox", large, Some(Layout::Meet)),
            ("chrome", "Meet - Docs - Google Docs", large, None),
            ("chrome", "Meet the team - YouTube", large, None),
            ("chrome", "Google Meet - Google Chrome", large, None),
            ("chrome", "Weekly sync | Microsoft Teams - Google Chrome", large, Some(Layout::Teams)),
            ("firefox", "Chat | Microsoft Teams — Mozilla Firefox", large, None),
            ("chrome", "Zoom Meeting - Google Chrome", large, Some(Layout::Zoom)),
            ("chrome", "Zoom meeting tips - YouTube", large, None),
            ("chrome", "Inbox - Gmail", large, None),
            ("notepad", "Meet - abc-defg-hij", large, None),
            ("slack", "Weekly sync | Microsoft Teams", large, None),
        ] {
            assert_eq!(layout(app, title, size, &browsers()), expected, "{app}: {title}");
        }
        assert!(is_call_program("ms-teams", &browsers()) && !is_call_program("chrome", &browsers()));
    }

    #[test]
    fn the_name_of_a_meeting_is_taken_and_the_name_of_a_program_is_not() {
        for (layout, title, expected) in [
            (Layout::Teams, "Weekly sync | Microsoft Teams", Some("Weekly sync")),
            (Layout::Teams, "Reunión semanal | Microsoft Teams — Mozilla Firefox", Some("Reunión semanal")),
            (Layout::Teams, "Chat | Pedro | Microsoft Teams", None),
            (Layout::Teams, "Daily Norte", Some("Daily Norte")),
            (Layout::Teams, "  Daily Norte - Microsoft Teams - Google Chrome", Some("Daily Norte")),
            (Layout::Teams, "Microsoft Teams - Google Chrome", None),
            (Layout::Teams, "Line\nbreak | Microsoft Teams", Some("Linebreak")),
            (Layout::Meet, "Meet – Planning Q3 - Google Chrome", Some("Planning Q3")),
            (Layout::Meet, "Meet - Planning Q3 and 2 more pages - Personal - Microsoft\u{200b} Edge", Some("Planning Q3")),
            (Layout::Meet, "Meet - Plan y 1 página más - Personal - Microsoft\u{200b} Edge", Some("Plan")),
            (Layout::Meet, "Meet - abc-defg-hij - Google Chrome", None),
            (Layout::Zoom, "Zoom Meeting", None),
        ] {
            assert_eq!(name(layout, title).as_deref(), expected, "{title}");
        }
        assert_eq!(name(Layout::Teams, &format!("{} | Microsoft Teams", "ñ".repeat(300))).unwrap().chars().count(), LONGEST_NAME);
    }

    #[test]
    fn a_page_with_no_name_is_known_by_its_room() {
        assert_eq!(key(Layout::Meet, "Meet - abc-defg-hij - Google Chrome").as_deref(), Some("abc-defg-hij"));
        assert_eq!(key(Layout::Meet, "Meet - abc-defg-hij and 1 more page - Personal - Microsoft\u{200b} Edge").as_deref(), Some("abc-defg-hij"));
        assert_eq!(key(Layout::Meet, "Meet - Planning Q3").as_deref(), Some("Planning Q3"));
        assert_eq!(key(Layout::Zoom, "Zoom Meeting"), None);
    }
}

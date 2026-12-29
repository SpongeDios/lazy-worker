import CoreAudio
import CoreGraphics
import Foundation
import IOKit.audio

// Pure functions of the helper's screen mode: which window is a meeting, and which color marks the speaker. They ask
// the system nothing, so `tests/ClassifyTests.swift` runs them with `npm run test:capture`. A title is read here and
// never sent, except the name of the meeting that `meetingName` takes out of a call window (the vault keeps it). Every pattern below is a first guess from what each program documents or shows; the ones that need the
// device are listed in docs/design/meetings/build-log.md ("Teams, Meet and Zoom: device checks").

/// Words that say a window of Zoom is a meeting (and not its home window with the chat and the contacts), in the
/// languages of Zoom's interface: a title in another language is not found, and no layout, picture or name follows.
let zoomMeetingWords = [
    "meeting", "webinar", "reunión", "reunion", "seminario", "reunião", "réunion", "besprechung", "riunione", "vergadering",
    "spotkanie", "toplantı", "встреча", "собрание", "会议", "會議", "会議", "ミーティング", "회의", "미팅",
]

/// The first part of a Teams title (`Chat | Pedro | Microsoft Teams`) when the window is the main window of Teams, with
/// its chats, teams and calendar. A call window is titled by its meeting (`Weekly sync | Microsoft Teams`).
let teamsSections: Set<String> = [
    "chat", "activity", "actividad", "calendar", "calendario", "teams", "equipos", "calls", "llamadas", "files", "archivos",
    "apps", "aplicaciones", "onedrive", "viva engage", "viva insights", "communities", "comunidades", "notifications",
    "notificaciones", "settings", "configuracion", "ajustes", "search", "buscar", "welcome", "bienvenido", "bienvenida",
    "sign in", "iniciar sesion", "assignments", "tareas", "approvals", "aprobaciones", "workflows", "microsoft teams", "loading", "cargando",
]

/// Pages that are never a call, whatever else their title says.
let notMeetingPages = ["youtube", "google docs", "google sheets", "google slides", "google drive", "gmail", "google calendar", "wikipedia", "notion", "github"]

private func plain(_ text: String) -> String {
    text.folding(options: [.diacriticInsensitive, .caseInsensitive], locale: nil)
        .replacingOccurrences(of: "\u{2013}", with: "-").replacingOccurrences(of: "\u{2014}", with: "-")
        .trimmingCharacters(in: .whitespaces)
}

private func isBundle(_ bundle: String, _ id: String) -> Bool { bundle == id || bundle.hasPrefix(id + ".") }

/// Whether the title of a Teams window is a call and not the main window or a loading screen.
func isTeamsCall(_ title: String) -> Bool {
    let text = plain(title)
    guard !text.isEmpty else { return false }
    let first = text.components(separatedBy: " | ").first?.trimmingCharacters(in: .whitespaces) ?? text
    return !teamsSections.contains(first)
}

/// Meet titles its page `Meet - abc-defg-hij` (or `Meet - Event name`), and a browser adds its own name after it.
func isMeetPage(_ title: String) -> Bool {
    let text = plain(title)
    guard text.hasPrefix("meet -") || text.hasPrefix("meet:") else { return false }
    return !notMeetingPages.contains { text.contains($0) }
}

/// How the window of a program is told apart from the others of the same program. Returns `zoom`, `meet`, `teams`
/// or nil (not a meeting). `browsers` are the application ids that are browsers: only a page that is a meeting counts there.
func classifyWindow(bundle: String, title: String, width: Double, height: Double, browsers: Set<String>) -> String? {
    let text = plain(title)
    if isBundle(bundle, "us.zoom.xos") {
        return zoomMeetingWords.contains { text.contains(plain($0)) } ? "zoom" : nil
    }
    if isBundle(bundle, "com.microsoft.teams2") || isBundle(bundle, "com.microsoft.teams") {
        // The main window is where the chats are: never a meeting, whatever it shows. A call window is large enough for a stage.
        return width >= 480 && height >= 320 && isTeamsCall(title) ? "teams" : nil
    }
    guard browsers.contains(where: { isBundle(bundle, $0) }) else { return nil }
    if isMeetPage(title) { return "meet" }
    // Teams in a browser (teams.microsoft.com, teams.live.com): `<meeting> | Microsoft Teams`, never the chats.
    if text.contains("microsoft teams") {
        return width >= 480 && height >= 320 && isTeamsCall(title) ? "teams" : nil
    }
    // The web client of Zoom (app.zoom.us): a title that names Zoom and a meeting, on no page of a video or a document.
    if text.contains("zoom") && zoomMeetingWords.contains(where: { text.contains(plain($0)) }) && !notMeetingPages.contains(where: { text.contains($0) }) {
        return "zoom"
    }
    return nil
}

/// The longest name of a meeting that is sent, in characters.
let meetingNameLimit = 120

/// The name of the meeting in the title of a window that `classifyWindow` called a meeting, or nil when the title holds
/// none: Teams `Weekly sync | Microsoft Teams` (the part before the first ` | `, or the whole title when there is none), Meet `Meet - Event name` (never its
/// code, `abc-defg-hij`), and Zoom none (its titles only say "Zoom Meeting"). A browser's own name after the page goes.
func meetingName(layout: String, title: String) -> String? {
    var text = title.replacingOccurrences(of: "\u{2013}", with: "-").replacingOccurrences(of: "\u{2014}", with: "-")
    text = String(text.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) })
    var name: String
    switch layout {
    case "teams":
        if let first = text.components(separatedBy: " | ").first, text.contains(" | ") {
            name = first
        } else {
            // The new Teams titles its call window with the bare name (`Daily Norte`); a browser may add ` - Microsoft Teams - Chrome`.
            name = text
            if let suffix = name.range(of: " - microsoft teams", options: .caseInsensitive) { name = String(name[..<suffix.lowerBound]) }
        }
        // What is left of a title that names Teams itself (`Microsoft Teams - Google Chrome` while it loads, the native
        // `Microsoft Teams (work or school)`) is the program, not a meeting.
        if plain(name).hasPrefix("microsoft teams") { return nil }
    case "meet":
        let parts = text.components(separatedBy: " - ")
        guard parts.count >= 2, plain(parts[0]) == "meet" else { return nil }
        name = parts[1]
        if name.range(of: "^[a-z]{3}-[a-z]{4}-[a-z]{3}$", options: .regularExpression) != nil { return nil }
    default:
        return nil
    }
    name = name.trimmingCharacters(in: .whitespaces)
    guard !name.isEmpty, !teamsSections.contains(plain(name)) else { return nil }
    return String(name.prefix(meetingNameLimit))
}

/// What tells the window of one meeting from another of the same program: its name, or the room of a Meet page with no
/// name. Nil when the title says neither (Zoom). It is compared and forgotten, never shown.
func meetingKey(layout: String, title: String) -> String? {
    if let name = meetingName(layout: layout, title: title) { return name }
    guard layout == "meet", let room = title.range(of: "[a-z]{3}-[a-z]{4}-[a-z]{3}", options: .regularExpression) else { return nil }
    return String(title[room])
}

/// Whether a call window of a program (not a browser page) is open, minimized or behind others included: a browser keeps
/// its window when the call ends, and a page in another tab is not on screen, so only a program's window tells that the
/// call is over.
func isCallProgram(bundle: String, browsers: Set<String>) -> Bool {
    !browsers.contains(where: { isBundle(bundle, $0) })
}

// MARK: - the call of a program

/// Whether a power assertion says that a program is in a call. Meeting programs keep the display awake during a call
/// and let it go when the call ends, while their microphone may stay open (Teams). The rules are the ones that
/// meeting-transcriber (github.com/pasrom/meeting-transcriber, MIT, `PowerAssertionDetector.swift`) measured: Teams
/// names it "Microsoft Teams Call in progress" (its "Video Wake Lock" stays without a call, so only the name counts),
/// Zoom names it after itself or with Apple's placeholder, so the display-sleep types count there, and Webex says "On a
/// call" or its name. `bundle` is the application that holds the process, its helpers included.
func isCallAssertion(bundle: String, name: String, type: String) -> Bool {
    let text = plain(name)
    if isBundle(bundle, "com.microsoft.teams2") || isBundle(bundle, "com.microsoft.teams") {
        return text.contains("call in progress")
    }
    if isBundle(bundle, "us.zoom.xos") {
        return text.contains("zoom") || type == "PreventUserIdleDisplaySleep" || type == "NoDisplaySleepAssertion"
    }
    if isBundle(bundle, "Cisco-Systems.Spark") || isBundle(bundle, "com.webex.meetingmanager") {
        return text.contains("webex") || text.contains("on a call")
    }
    return false
}

/// The application that a program belongs to: the outermost `.app` folder of its path, so a helper inside a program
/// (`Microsoft Teams.app/Contents/Helpers/...`) counts as that program. Nil outside an application.
func outermostApp(_ path: String) -> String? {
    guard let range = path.range(of: ".app/") else { return path.hasSuffix(".app") ? path : nil }
    return String(path[..<range.lowerBound]) + ".app"
}

// MARK: - the mark of the speaker

/// Hue, saturation and value of a pixel, in 0...1 (hue in degrees).
func hsv(_ r: Int, _ g: Int, _ b: Int) -> (h: Double, s: Double, v: Double) {
    let (red, green, blue) = (Double(r) / 255, Double(g) / 255, Double(b) / 255)
    let high = max(red, green, blue)
    let low = min(red, green, blue)
    let delta = high - low
    guard delta > 0 else { return (0, 0, high) }
    var hue: Double
    if high == red { hue = 60 * ((green - blue) / delta).truncatingRemainder(dividingBy: 6) }
    else if high == green { hue = 60 * ((blue - red) / delta + 2) }
    else { hue = 60 * ((red - green) / delta + 4) }
    if hue < 0 { hue += 360 }
    return (hue, high == 0 ? 0 : delta / high, high)
}

/// Whether a pixel has the color that a layout draws around the tile of the speaker: Zoom green, Meet blue, Teams
/// indigo (its brand purple, #5B5FC7 and #6264A7, hue about 238). The Teams range is a first guess to tune on the device.
func isMark(_ layout: String, _ r: Int, _ g: Int, _ b: Int) -> Bool {
    let color = hsv(r, g, b)
    switch layout {
    case "zoom": return color.h >= 100 && color.h <= 150 && color.s >= 0.55 && color.v >= 0.45
    case "meet": return color.h >= 200 && color.h <= 232 && color.s >= 0.45 && color.v >= 0.6
    case "teams": return color.h >= 234 && color.h <= 262 && color.s >= 0.35 && color.v >= 0.45
    default: return false
    }
}

/// Whether a window can be given to `SCContentFilter(desktopIndependentWindow:)`: it is on screen, it has a size, and
/// its frame meets a display. The system asserts (and ends the helper) for a window that fails this, which Teams keeps
/// as hidden windows. `displays` are the frames of the active displays in the same (global, top-left) coordinates.
func onDisplay(frame: CGRect, onScreen: Bool, displays: [CGRect]) -> Bool {
    guard onScreen, frame.width >= 1, frame.height >= 1, !frame.isNull, !frame.isInfinite else { return false }
    return displays.contains { !$0.intersection(frame).isEmpty }
}

// MARK: - headphones

// Adapted from Anarlog (`crates/audio-device/src/device.rs`, `macos.rs` and `lib.rs`, https://github.com/fastrepl/anarlog
// at d96708d806b9b8153b7f4ed3132b325ae8e35111, MIT License, Copyright (c) 2023-present Fastrepl, Inc.: see
// `src/meetings/LICENSE-anarlog.txt`). Written again in Swift, with the words of our own list added.

/// How a device is connected.
enum Connection { case bluetooth, usb, builtIn, other }

/// What a device says that it is, by the terminal type of its output streams.
enum Declared { case headphones, speaker, nothing }

/// Reads the terminal types, in the words of Core Audio or in the codes of USB (`IOAudioTypes.h`), which some drivers
/// pass on as they are. A device that has a speaker too is a speaker.
func declares(_ terminals: [UInt32]) -> Declared {
    let speakers: Set<UInt32> = [
        kAudioStreamTerminalTypeSpeaker, UInt32(OUTPUT_SPEAKER), UInt32(OUTPUT_DESKTOP_SPEAKER), UInt32(OUTPUT_ROOM_SPEAKER), UInt32(OUTPUT_COMMUNICATION_SPEAKER),
        UInt32(BIDIRECTIONAL_SPEAKERPHONE_NO_ECHO_REDX), UInt32(BIDIRECTIONAL_ECHO_SUPPRESSING_SPEAKERPHONE), UInt32(BIDIRECTIONAL_ECHO_CANCELING_SPEAKERPHONE),
    ]
    let headphones: Set<UInt32> = [
        kAudioStreamTerminalTypeHeadphones, kAudioStreamTerminalTypeHeadsetMicrophone, UInt32(OUTPUT_HEADPHONES), UInt32(BIDIRECTIONAL_HEADSET),
    ]
    if terminals.contains(where: speakers.contains) { return .speaker }
    return terminals.contains(where: headphones.contains) ? .headphones : .nothing
}

/// The product lines that a whole room hears: speakerphones, portable and home speakers, and televisions. Each one is the
/// start of a word of the name, in lower case and with a space for every other sign; a space at the end asks for the whole
/// word. The makers of headphones are here by the line and never by the maker alone (Jabra Elite, Marshall Major, Sony WH).
/// `ROOM_DEVICES` in `platform/meeting_audio.rs` holds the same words for Ubuntu, and its test compares both.
let roomDevices = [
    "jabra speak", "poly sync", "plantronics sync", "calisto", "powerconf", "emeet", "yealink cp", "yealink sp", "epos expand", "sennheiser sp ",
    "boom ", "megaboom", "wonderboom", "hyperboom", "epicboom", "miniboom", "ue roll", "boombox", "partybox", "soundbar", "sound bar", "linkbuds speaker",
    "jbl flip", "jbl charge", "jbl clip", "jbl go", "jbl xtreme", "jbl pulse", "jbl grip", "jbl bar", "jbl authentics",
    "revolve", "soundtouch", "soundlink flex", "soundlink micro", "soundlink mini", "soundlink max", "soundlink plus", "soundlink home", "soundlink color",
    "emberton", "willen ", "stanmore", "acton ", "woburn", "kilburn", "stockwell", "tufton", "middleton", "bromley",
    "srs ", "ult field", "ult tower", "beosound", "beolit", "beolab", "beoplay a", "beoplay p", "beoplay m", "beoplay s",
    "sonos roam", "sonos move", "sonos era", "sonos play", "sonos one", "sonos five", "homepod", "echo ", "nest mini", "nest audio", "nest hub", "google home",
    "soundcore motion", "soundcore flare", "soundcore mini", "soundcore rave", "soundcore select", "soundcore 2 ", "soundcore 3 ",
    "stormbox", "onyx studio", "aura studio", "edifier r1", "edifier r2", "edifier mr", "tv ",
]

/// Whether the name is one of `roomDevices`. "Acton's AirPods" is not: an apostrophe joins its word.
func namesRoomDevice(_ name: String) -> Bool {
    let joined = name.lowercased().filter { $0 != "'" && $0 != "\u{2019}" }
    let words = " " + joined.split { !$0.isLetter && !$0.isNumber }.joined(separator: " ") + " "
    return roomDevices.contains { words.contains(" " + $0) }
}

private func says(_ name: String, _ words: [String]) -> Bool { words.contains { name.contains($0) } }

/// Whether an output is headphones, from its name, its connection and what it says of itself. Few Bluetooth headphones have a
/// name that says so (`WH-1000XM5`), so a Bluetooth output is headphones unless it says or looks like a speaker. The two
/// mistakes do not cost the same: a room taken for headphones gives the words of others to the person, and headphones taken
/// for a room only leave the voices to be measured. So a name that may be a room device answers no.
func namesHeadphones(_ name: String, connection: Connection, says declared: Declared) -> Bool {
    let advertised = declared == .headphones
    let lower = name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    let named = says(lower, ["headphone", "headset", "earphone", "airpod", "earbud", "earpod", "buds"])
    // A speaker may say that it is headphones, and speakerphones do: a name that is surely of a room wins.
    let room = namesRoomDevice(name) && (!named || lower.contains("linkbuds speaker"))
    switch connection {
    case .bluetooth:
        let speaker = lower.contains("speaker") && !says(lower, ["speaker's", "speaker\u{2019}s"])
        if room || speaker && !named { return false }
        return advertised || named || declared == .nothing && !says(lower, ["speaker", "soundlink", "sonos"])
    // Many USB headsets say that they are a speaker, so there the name is asked too.
    case .usb: return !room && (advertised || named)
    case .builtIn: return advertised || lower.contains("headphone")
    case .other: return advertised && !room
    }
}

/// Whether everything that plays goes to headphones (`playing` holds one answer for each device that plays). With nothing
/// playing, the default output (`standard`) answers.
func playsOnlyToHeadphones(playing: [Bool], standard: Bool) -> Bool {
    playing.isEmpty ? standard : playing.allSatisfy { $0 }
}

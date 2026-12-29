import CoreAudio
import Foundation

// Run: npm run test:capture. Window titles are fixtures; the real ones are device checks.
@main struct ClassifyTests {
    static var failed = 0

    static func check(_ got: String?, _ want: String?, _ what: String) {
        if got != want { failed += 1; print("FAIL \(what): got \(got ?? "nil"), want \(want ?? "nil")") }
    }

    static func checkFlag(_ got: Bool, _ want: Bool, _ what: String) {
        if got != want { failed += 1; print("FAIL \(what): got \(got), want \(want)") }
    }

    static func main() {
        let screen = CGRect(x: 0, y: 0, width: 1512, height: 982)
        let window = CGRect(x: 100, y: 100, width: 800, height: 600)
        checkFlag(onDisplay(frame: window, onScreen: true, displays: [screen]), true, "a window on the display")
        checkFlag(onDisplay(frame: CGRect(x: 1400, y: 900, width: 800, height: 600), onScreen: true, displays: [screen]), true, "a window half off the display")
        checkFlag(onDisplay(frame: window, onScreen: false, displays: [screen]), false, "a window that is not on screen")
        checkFlag(onDisplay(frame: CGRect(x: 5000, y: 100, width: 800, height: 600), onScreen: true, displays: [screen]), false, "a window beside every display")
        checkFlag(onDisplay(frame: .zero, onScreen: true, displays: [screen]), false, "an empty frame")
        checkFlag(onDisplay(frame: window, onScreen: true, displays: []), false, "no display")
        let browsers: Set<String> = ["com.google.Chrome", "com.apple.Safari", "org.mozilla.firefox", "com.microsoft.edgemac", "com.brave.Browser", "company.thebrowser.Browser"]
        let cases: [(String, String, Double, Double, String?)] = [
            ("us.zoom.xos", "Zoom Meeting", 1280, 720, "zoom"),
            ("us.zoom.xos", "Reunión de Zoom", 1280, 720, "zoom"),
            ("us.zoom.xos", "Zoom Workplace", 900, 600, nil),
            ("com.microsoft.teams2", "Weekly sync | Microsoft Teams", 1100, 700, "teams"),
            ("com.microsoft.teams2", "Sincronización semanal | Microsoft Teams", 1100, 700, "teams"),
            ("com.microsoft.teams2", "Chat | Pedro Ruiz | Microsoft Teams", 1400, 900, nil),
            ("com.microsoft.teams2", "Calendario | Microsoft Teams", 1400, 900, nil),
            ("com.microsoft.teams2", "Microsoft Teams", 600, 400, nil),
            ("com.microsoft.teams2", "Weekly sync | Microsoft Teams", 320, 200, nil),
            ("com.microsoft.teams2", "", 1100, 700, nil),
            ("com.microsoft.teams", "Meeting with Laura | Microsoft Teams", 1000, 700, "teams"),
            ("com.google.Chrome", "Meet - abc-defg-hij - Google Chrome", 1440, 900, "meet"),
            ("com.apple.Safari", "Meet – abc-defg-hij", 1440, 900, "meet"),
            ("org.mozilla.firefox", "Meet - abc-defg-hij — Mozilla Firefox", 1440, 900, "meet"),
            ("com.google.Chrome", "Meet - Docs - Google Docs", 1440, 900, nil),
            ("com.google.Chrome", "meet notes - Google Docs", 1440, 900, nil),
            ("com.google.Chrome", "Meet the team - YouTube", 1440, 900, nil),
            ("com.google.Chrome", "Google Meet", 1440, 900, nil),
            ("com.google.Chrome", "Weekly sync | Microsoft Teams - Google Chrome", 1440, 900, "teams"),
            ("com.apple.Safari", "Chat | Microsoft Teams", 1440, 900, nil),
            ("org.mozilla.firefox", "Reunión semanal | Microsoft Teams — Mozilla Firefox", 1440, 900, "teams"),
            ("com.google.Chrome", "Zoom Meeting - Google Chrome", 1440, 900, "zoom"),
            ("com.microsoft.edgemac", "Reunión de Zoom", 1440, 900, "zoom"),
            ("com.google.Chrome", "Zoom meeting tips - YouTube", 1440, 900, nil),
            ("com.google.Chrome", "Inbox - Gmail", 1440, 900, nil),
            ("com.brave.Browser", "Meet - abc-defg-hij", 1440, 900, "meet"),
            ("com.apple.Notes", "Meet - abc-defg-hij", 1440, 900, nil),
            ("com.tinyspeck.slackmacgap", "Weekly sync | Microsoft Teams", 1440, 900, nil),
        ]
        for (bundle, title, w, h, want) in cases {
            check(classifyWindow(bundle: bundle, title: title, width: w, height: h, browsers: browsers), want, "\(bundle) \"\(title)\" \(Int(w))x\(Int(h))")
        }
        // The ring of the speaker: Teams indigo is Teams only, green is Zoom only, blue is Meet only.
        let names: [(String, String, String?)] = [
            ("teams", "Weekly sync | Microsoft Teams", "Weekly sync"),
            ("teams", "Weekly sync | Microsoft Teams - Google Chrome", "Weekly sync"),
            ("teams", "Reunión semanal | Microsoft Teams — Mozilla Firefox", "Reunión semanal"),
            ("teams", "Microsoft Teams", nil),
            ("teams", "Chat | Microsoft Teams", nil),
            ("teams", "Chat | Pedro | Microsoft Teams", nil),
            ("teams", "Daily Norte", "Daily Norte"),
            ("teams", "  Daily Norte - Microsoft Teams - Google Chrome", "Daily Norte"),
            ("teams", "Microsoft Teams - Google Chrome", nil),
            ("teams", "Microsoft Teams (work or school)", nil),
            ("teams", "Microsoft Teams (work or school) - Microsoft Teams", nil),
            ("teams", "microsoft teams", nil),
            ("meet", "Meet - Planning Q3 - Google Chrome", "Planning Q3"),
            ("meet", "Meet – Planning Q3", "Planning Q3"),
            ("meet", "Meet - abc-defg-hij - Google Chrome", nil),
            ("meet", "Meet – abc-defg-hij", nil),
            ("zoom", "Zoom Meeting", nil),
            ("teams", String(repeating: "a", count: 300) + " | Microsoft Teams", String(repeating: "a", count: meetingNameLimit)),
            ("teams", "Line\nbreak | Microsoft Teams", "Linebreak"),
        ]
        for (layout, title, want) in names {
            check(meetingName(layout: layout, title: title), want, "name of \(title.prefix(40))")
            if let want { check(meetingKey(layout: layout, title: title), want, "key of \(title.prefix(40))") }
        }
        check(meetingKey(layout: "meet", title: "Meet - abc-defg-hij - Google Chrome"), "abc-defg-hij", "a room with no name")
        check(meetingKey(layout: "zoom", title: "Zoom Meeting"), nil, "Zoom does not tell its meetings apart")
        checkFlag(isCallProgram(bundle: "com.microsoft.teams2", browsers: browsers), true, "Teams is a program")
        checkFlag(isCallProgram(bundle: "com.google.Chrome.app.abc", browsers: browsers), false, "a page of Chrome is not")
        let assertions: [(String, String, String, Bool)] = [
            ("com.microsoft.teams2", "Microsoft Teams Call in progress", "PreventUserIdleDisplaySleep", true),
            ("com.microsoft.teams2", "Video Wake Lock", "PreventUserIdleDisplaySleep", false),
            ("com.microsoft.teams", "call in progress", "NoIdleSleepAssertion", true),
            ("us.zoom.xos", "Zoom Video Communication", "NoIdleSleepAssertion", true),
            ("us.zoom.xos", "Describe Activity Type", "PreventUserIdleDisplaySleep", true),
            ("us.zoom.xos", "Describe Activity Type", "PreventUserIdleSystemSleep", false),
            ("Cisco-Systems.Spark", "On a call", "PreventUserIdleDisplaySleep", true),
            ("Cisco-Systems.Spark", "Playing video", "PreventUserIdleDisplaySleep", false),
            ("com.google.Chrome", "call in progress", "PreventUserIdleDisplaySleep", false),
            ("com.spotify.client", "Spotify is playing", "PreventUserIdleSystemSleep", false),
        ]
        for (bundle, name, type, want) in assertions {
            checkFlag(isCallAssertion(bundle: bundle, name: name, type: type), want, "\(bundle) \(name) \(type)")
        }
        check(outermostApp("/Applications/Microsoft Teams.app/Contents/Helpers/Microsoft Teams WebView.app/Contents/MacOS/x"), "/Applications/Microsoft Teams.app", "a helper belongs to its program")
        check(outermostApp("/Applications/zoom.us.app"), "/Applications/zoom.us.app", "an app")
        check(outermostApp("/usr/bin/caffeinate"), nil, "no app")
        let hues: [(String, Int, Int, Int, Bool)] = [
            ("teams", 0x5B, 0x5F, 0xC7, true), ("teams", 0x62, 0x64, 0xA7, true), ("teams", 0x7F, 0x85, 0xF5, true),
            ("teams", 0x1A, 0x73, 0xE8, false), ("teams", 0x20, 0xC0, 0x40, false), ("teams", 0x80, 0x80, 0x80, false), ("teams", 0xC0, 0x30, 0x80, false),
            ("zoom", 0x5B, 0x5F, 0xC7, false), ("zoom", 0x2D, 0xC8, 0x4D, true), ("meet", 0x5B, 0x5F, 0xC7, false), ("meet", 0x1A, 0x73, 0xE8, true),
        ]
        for (layout, r, g, b, want) in hues {
            check(isMark(layout, r, g, b) ? "mark" : nil, want ? "mark" : nil, "\(layout) \(r),\(g),\(b)")
        }
        // The cases of Anarlog (see `namesHeadphones`): a name, whether the device says it is headphones, and the answer.
        let bluetooth: [(String, Bool, Bool)] = [
            ("EDIFIER R1280DBs", true, false), ("Edifier R1280DBS", false, false), ("Living Room Speaker", true, false), ("Living Room Speaker", false, false),
            ("EDIFIER W820NB", false, true), ("EDIFIER R1280DBs Headphones", false, true), ("AirPods Pro", true, true), ("AirPods Pro", false, true),
            ("WH-1000XM5", false, true), ("Bose QC45", false, true), ("Jabra Elite 85t", false, true), ("Bluetooth Audio", false, true),
            ("Bose SoundLink Flex", false, false), ("JBL Flip 6", false, false), ("Sonos Roam", false, false), ("HomePod mini", false, false),
            ("Sonos Ace", true, true), ("Bose SoundLink Around-Ear", true, true), ("Speaker's AirPods", true, true), ("Speaker\u{2019}s WH-1000XM5", true, true),
        ]
        for (name, advertised, want) in bluetooth {
            checkFlag(namesHeadphones(name, connection: .bluetooth, says: advertised ? .headphones : .nothing), want, "Bluetooth \(name), says so: \(advertised)")
        }
        let wired: [(String, Connection, Bool, Bool)] = [
            ("USB Headset", .usb, false, true), ("USB Audio Device", .usb, false, false), ("USB Audio Device", .usb, true, true), ("Jabra Speak 510", .usb, false, false),
            ("External Headphones", .builtIn, false, true), ("MacBook Pro Speakers", .builtIn, false, false), ("Headphones", .other, false, false), ("Studio Display", .other, false, false),
        ]
        for (name, connection, advertised, want) in wired {
            checkFlag(namesHeadphones(name, connection: connection, says: advertised ? .headphones : .nothing), want, "\(connection) \(name), says so: \(advertised)")
        }
        // A room device stays one even when it says that it is headphones, as speakerphones do over Bluetooth.
        let rooms = [
            "Jabra SPEAK 510", "Jabra Speak2 75", "Poly Sync 20", "Plantronics Calisto 3200", "Anker PowerConf S3", "eMeet Luna", "UE BOOM 2", "BOOM 3", "MEGABOOM 3",
            "Bose Revolve+ SoundLink", "Bose SoundLink Flex", "EMBERTON II", "Marshall Willen", "ACTON III", "SRS-XB13", "JBL Flip 6", "JBL Go 3", "JBL PartyBox 110",
            "Beosound A1", "Beolit 20", "Beoplay A1", "Echo Dot-4XK", "[TV] Samsung 7 Series", "LinkBuds Speaker", "Sonos Roam", "Soundcore 3", "HomePod mini",
        ]
        for name in rooms {
            for declared in [Declared.headphones, .nothing, .speaker] {
                checkFlag(namesHeadphones(name, connection: .bluetooth, says: declared), false, "Bluetooth \(name), declares \(declared)")
            }
            checkFlag(namesHeadphones(name, connection: .usb, says: .headphones), false, "USB \(name)")
        }
        let personal = [
            "MAJOR IV", "Marshall Monitor II A.N.C.", "WH-1000XM5", "WF-1000XM4", "LinkBuds S", "ULT WEAR", "Jabra Elite 85t", "Jabra Evolve2 65", "JBL Tune 760NC", "JBL Live Pro 2",
            "JBL Quantum 800", "Beoplay H95", "Beoplay EX", "Bose QC Ultra", "Poly Voyager Focus 2", "Soundcore Life Q30", "Soundcore Liberty 4", "EDIFIER W820NB", "Sennheiser Sport True Wireless",
            "Momentum 4", "Echo Buds", "Acton\u{2019}s WH-1000XM5", "Galaxy Buds2 Pro", "Beats Studio Pro",
        ]
        for name in personal {
            checkFlag(namesHeadphones(name, connection: .bluetooth, says: .headphones), true, "Bluetooth \(name), says so")
            checkFlag(namesHeadphones(name, connection: .bluetooth, says: .nothing), true, "Bluetooth \(name)")
        }
        checkFlag(namesHeadphones("Bluetooth Audio", connection: .bluetooth, says: .speaker), false, "Bluetooth that says it is a speaker")
        checkFlag(namesHeadphones("USB Headset", connection: .usb, says: .speaker), true, "a USB headset that says it is a speaker")
        let terminals: [([UInt32], Declared)] = [
            ([kAudioStreamTerminalTypeHeadphones], .headphones), ([0x0302], .headphones), ([0x0402], .headphones), ([], .nothing), ([0], .nothing), ([kAudioStreamTerminalTypeHDMI], .nothing),
            ([kAudioStreamTerminalTypeSpeaker], .speaker), ([0x0301], .speaker), ([0x0304], .speaker), ([0x0405], .speaker), ([kAudioStreamTerminalTypeHeadphones, 0x0304], .speaker),
        ]
        for (streams, want) in terminals {
            checkFlag(declares(streams) == want, true, "terminal types \(streams)")
        }
        checkFlag(playsOnlyToHeadphones(playing: [], standard: true), true, "nothing plays: the default output answers")
        checkFlag(playsOnlyToHeadphones(playing: [], standard: false), false, "nothing plays, and the default is a speaker")
        checkFlag(playsOnlyToHeadphones(playing: [true, false], standard: true), false, "one speaker that plays is enough")
        checkFlag(playsOnlyToHeadphones(playing: [true], standard: false), true, "headphones that play win over a default speaker")
        print(failed == 0 ? "ok" : "\(failed) failed")
        exit(failed == 0 ? 0 : 1)
    }
}

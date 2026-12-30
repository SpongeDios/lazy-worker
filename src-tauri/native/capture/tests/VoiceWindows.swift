// In-memory windows for npm run test:voices. Link the capture helper's actual title, color, border and Vision readers.
// No window server, microphone or capture session. Reachable I/O would mean the fixture started the real watcher.
import CoreGraphics
import CoreText
import Foundation

struct NoCapture {
    func event(_ event: [String: Any]) { fatalError("unexpected screen event") }
    func send(kind: UInt8, _ data: Data, droppable: Bool) { fatalError("unexpected capture") }
}
let wire = NoCapture()
func readCommands(_ handle: @escaping ([String: Any]) -> Void, end: @escaping () -> Void) { fatalError("unexpected watcher") }

@main
struct VoiceWindows {
    let program: String
    let bundle: String
    let title: String
    let color: CGColor

    init(_ program: String, _ bundle: String, _ title: String, _ rgb: (CGFloat, CGFloat, CGFloat)) {
        self.program = program
        self.bundle = bundle
        self.title = title
        color = CGColor(srgbRed: rgb.0, green: rgb.1, blue: rgb.2, alpha: 1)
    }

    // Index 3 is this device. Index 4 has no label. Change seats between reads.
    func frame(_ active: Int?, shift: Int) -> [String: Any] {
        let width = 1080, height = 640
        let layout = classifyWindow(bundle: bundle, title: title, width: Double(width), height: Double(height), browsers: ["com.apple.Safari"])
        precondition(layout == (program == "slack" ? nil : program))
        let canvas = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                               space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        canvas.setFillColor(gray: 0.05, alpha: 1)
        canvas.fill(CGRect(x: 0, y: 0, width: width, height: height))
        // A filled button of the right color must not trigger a reading.
        canvas.setFillColor(color)
        canvas.fill(CGRect(x: 480, y: 10, width: 120, height: 38))
        var scripted: [Double]?
        for (index, label) in ["Rosa Vega (Host)", "Alan Soto", "Marta Ruiz", "Vera Luna (You)", "", "Muted"].enumerated() {
            let seat = (index + shift) % 6
            let tile = CGRect(x: 8 + 356 * (seat % 3), y: 60 + 288 * (seat / 3), width: 348, height: 280)
            canvas.setFillColor(gray: 0.15 + CGFloat(index) * 0.025, alpha: 1)
            canvas.fill(tile)
            if active == index {
                canvas.setStrokeColor(color)
                canvas.setLineWidth(4)
                canvas.stroke(tile.insetBy(dx: 2, dy: 2))
                scripted = topLeft(tile.applying(CGAffineTransform(scaleX: 1 / CGFloat(width), y: 1 / CGFloat(height))))
            }
            let text = NSAttributedString(string: label, attributes: [
                .init(kCTFontAttributeName as String): CTFontCreateWithName("Helvetica" as CFString, 23, nil),
                .init(kCTForegroundColorAttributeName as String): CGColor(gray: 1, alpha: 1)
            ])
            canvas.textPosition = CGPoint(x: tile.minX + 14, y: tile.minY + 16)
            CTLineDraw(CTLineCreateWithAttributedString(text), canvas)
        }
        let image = canvas.makeImage()!
        let described = describe(image, accurate: true, tiles: false, faces: false)
        let small = rgbaBytes(image, maxWidth: 1920, maxPixels: 1920 * 1200)!
        let detected = small.data.withUnsafeBytes {
            markedTile($0.bindMemory(to: UInt8.self).baseAddress!, width: small.width, height: small.height, layout: program)
        }
        // Slack has no native rule. Supply only a tile location to the lab, never a participant name.
        let highlight = program == "slack" ? scripted : detected
        return ["frame": 0, "layout": program, "w": width, "h": height, "texts": described.texts, "highlight": highlight as Any]
    }

    static func main() throws {
        let programs = [
            VoiceWindows("teams", "com.microsoft.teams2", "Boat club | Microsoft Teams", (0.42, 0.37, 0.84)),
            VoiceWindows("zoom", "us.zoom.xos", "Zoom Meeting", (0.13, 0.82, 0.31)),
            VoiceWindows("meet", "com.apple.Safari", "Meet - Boat club", (0.13, 0.51, 0.94)),
            VoiceWindows("slack", "com.tinyspeck.slackmacgap", "Huddle", (0.16, 0.70, 0.60))
        ]
        for app in programs where CommandLine.arguments.count == 1 || CommandLine.arguments.contains(app.program) {
            for (index, active) in [0, 1, 2, nil, 3, 4, 0, 0].enumerated() {
                let data = try JSONSerialization.data(withJSONObject: app.frame(active, shift: index % 5))
                print(String(decoding: data, as: UTF8.self))
            }
        }
    }
}

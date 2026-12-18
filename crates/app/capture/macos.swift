// cueframe-capture: records one macOS window with ScreenCaptureKit for Cueframe Studio.
//
//   cueframe-capture windows [--exclude-pid PID]   JSON list of windows that can be recorded
//   cueframe-capture record WINDOW_ID OUT.mov       records until "stop" or end of stdin
//
// Beside OUT.mov it writes OUT.mov.events.json: the pointer's position while over the window and
// primary-button presses there, in recording time and as fractions of the recorded frame. Keys
// and typed text are never recorded.
//
// `record` writes one JSON object per line to stdout: {"event":"started"}, then either
// {"event":"finished","seconds":S,"reason":R?} or {"event":"failed","reason":R}. Studio runs this
// as a separate process, like ffmpeg; it never claims a recording it did not get.
import AppKit
import AVFoundation
import CoreGraphics
import Foundation
import ScreenCaptureKit

func emit(_ object: [String: Any]) {
    let data = try! JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write("\n".data(using: .utf8)!)
}

func fail(_ reason: String, code: Int32 = 1) -> Never {
    emit(["event": "failed", "reason": reason])
    exit(code)
}

let permissionText = "Screen Recording is off for Cueframe Studio. Turn it on in System Settings › Privacy & Security › Screen & System Audio Recording, then try again."

func shareable() async -> SCShareableContent {
    guard CGPreflightScreenCaptureAccess() else {
        _ = CGRequestScreenCaptureAccess()
        fail(permissionText, code: 2)
    }
    do {
        return try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
    } catch {
        fail(permissionText + " (\(error.localizedDescription))", code: 2)
    }
}

func listWindows(excluding pid: pid_t?) async {
    let content = await shareable()
    let windows = content.windows.filter { window in
        window.windowLayer == 0 && window.frame.width >= 120 && window.frame.height >= 80
            && window.owningApplication != nil
            && window.owningApplication?.processID != pid
    }
    let list: [[String: Any]] = windows.map { window in
        [
            "id": window.windowID,
            "app": window.owningApplication?.applicationName ?? "",
            "title": window.title ?? "",
            "width": Int(window.frame.width),
            "height": Int(window.frame.height),
        ]
    }
    let data = try! JSONSerialization.data(withJSONObject: list, options: [.sortedKeys])
    FileHandle.standardOutput.write(data)
}

final class Recorder: NSObject, SCStreamDelegate, SCRecordingOutputDelegate, @unchecked Sendable {
    var stream: SCStream?
    var output: SCRecordingOutput?
    var started: Date?
    var stopReason: String?
    var finished = false
    var events: Events?

    func streamDidBecomeInactive(_ stream: SCStream) {
        stop(reason: "The window closed, so recording stopped.")
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        stop(reason: "Recording stopped: \(error.localizedDescription)")
    }

    func recordingOutputDidStartRecording(_ recordingOutput: SCRecordingOutput) {
        started = Date()
        DispatchQueue.main.async { self.events?.start() }
        emit(["event": "started"])
    }

    func recordingOutput(_ recordingOutput: SCRecordingOutput, didFailWithError error: Error) {
        fail("The recording could not be written: \(error.localizedDescription)")
    }

    func recordingOutputDidFinishRecording(_ recordingOutput: SCRecordingOutput) {
        finish()
    }

    func stop(reason: String?) {
        guard stopReason == nil, let stream else { return }
        stopReason = reason ?? ""
        Task {
            try? await stream.stopCapture()
            // The recording output finishes the file after the stream stops.
            try? await Task.sleep(nanoseconds: 3_000_000_000)
            self.finish()
        }
    }

    func finish() {
        guard !finished else { return }
        finished = true
        guard let started else { fail(stopReason?.isEmpty == false ? stopReason! : "Recording never started.") }
        events?.write()
        var event: [String: Any] = ["event": "finished", "seconds": Date().timeIntervalSince(started)]
        if let reason = stopReason, !reason.isEmpty { event["reason"] = reason }
        emit(event)
        exit(0)
    }
}

/// Pointer samples and clicks over the recorded window, as fractions of the recorded frame.
final class Events: @unchecked Sendable {
    let windowID: CGWindowID
    let path: String
    let frame: (Int, Int)
    /// The window's size in points when recording began; the frame shows that size.
    let first: CGSize
    var origin = Date()
    var cursor: [[String: Any]] = []
    var clicks: [[String: Any]] = []
    var last: (Double, Double)?
    var pressed = false
    var timer: Timer?

    init(windowID: CGWindowID, path: String, frame: (Int, Int), first: CGSize) {
        self.windowID = windowID
        self.path = path
        self.frame = frame
        self.first = first
    }

    func start() {
        origin = Date()
        timer = Timer.scheduledTimer(withTimeInterval: 1.0 / 60.0, repeats: true) { [weak self] _ in
            self?.sample()
        }
    }

    /// The window's bounds in global points from the top left, while it is on screen.
    func bounds() -> CGRect? {
        let info = CGWindowListCopyWindowInfo([.optionIncludingWindow], windowID) as? [[String: Any]]
        guard let entry = info?.first, let dict = entry[kCGWindowBounds as String] else { return nil }
        return CGRect(dictionaryRepresentation: dict as! CFDictionary)
    }

    func sample() {
        guard let bounds = bounds(), bounds.width > 0, bounds.height > 0,
              let screen = NSScreen.screens.first else { return }
        let mouse = NSEvent.mouseLocation
        // Global points, flipped to count from the top like window bounds.
        let (mx, my) = (mouse.x, screen.frame.height - mouse.y)
        let (wx, wy) = ((mx - bounds.minX) / bounds.width, (my - bounds.minY) / bounds.height)
        let down = NSEvent.pressedMouseButtons & 1 == 1
        defer { pressed = down }
        guard (0...1).contains(wx), (0...1).contains(wy) else { return }
        // A resized window is scaled to fit the first size, from the top left.
        let fit = min(first.width / bounds.width, first.height / bounds.height)
        let x = wx * bounds.width * fit / first.width
        let y = wy * bounds.height * fit / first.height
        let t = Int(Date().timeIntervalSince(origin) * 1_000_000)
        let point: [String: Any] = ["t_us": t, "x": x, "y": y]
        if down && !pressed { clicks.append(point) }
        if let last, abs(last.0 - x) < 0.001, abs(last.1 - y) < 0.001 { return }
        last = (x, y)
        cursor.append(point)
    }

    func write() {
        timer?.invalidate()
        let file: [String: Any] = [
            "version": 1,
            "frame": [frame.0, frame.1],
            "unavailable": ["keys"],
            "cursor": cursor,
            "clicks": clicks,
        ]
        if let data = try? JSONSerialization.data(withJSONObject: file, options: [.sortedKeys]) {
            try? data.write(to: URL(fileURLWithPath: path + ".events.json"))
        }
    }
}

func record(windowID: CGWindowID, to path: String) async {
    let content = await shareable()
    guard let window = content.windows.first(where: { $0.windowID == windowID }) else {
        fail("That window is no longer open.")
    }
    let filter = SCContentFilter(desktopIndependentWindow: window)
    let config = SCStreamConfiguration()
    let scale = CGFloat(filter.pointPixelScale)
    // Even pixel sizes keep encoders happy; a resized window scales into this frame.
    config.width = Int(window.frame.width * scale) / 2 * 2
    config.height = Int(window.frame.height * scale) / 2 * 2
    config.scalesToFit = true
    config.preservesAspectRatio = true
    config.showsCursor = true
    config.minimumFrameInterval = CMTime(value: 1, timescale: 30)
    let recorder = Recorder()
    recorder.events = Events(
        windowID: windowID, path: path, frame: (config.width, config.height), first: window.frame.size)
    let stream = SCStream(filter: filter, configuration: config, delegate: recorder)
    let settings = SCRecordingOutputConfiguration()
    settings.outputURL = URL(fileURLWithPath: path)
    settings.outputFileType = .mov
    settings.videoCodecType = .h264
    let output = SCRecordingOutput(configuration: settings, delegate: recorder)
    recorder.stream = stream
    recorder.output = output
    do {
        try stream.addRecordingOutput(output)
        try await stream.startCapture()
    } catch {
        fail("Recording could not start: \(error.localizedDescription)")
    }
    // Stop on "stop" or when Studio goes away (end of stdin).
    Thread.detachNewThread {
        while let line = readLine(), line.trimmingCharacters(in: .whitespaces) != "stop" {}
        recorder.stop(reason: nil)
    }
    // A window that closes does not always end the stream; check once a second.
    while true {
        try? await Task.sleep(nanoseconds: 1_000_000_000)
        if let now = try? await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: false),
           !now.windows.contains(where: { $0.windowID == windowID }) {
            recorder.stop(reason: "The window closed, so recording stopped.")
        }
    }
}

// ScreenCaptureKit needs a window-server connection and a main run loop (it shows its own
// recording indicator in the menu bar); an accessory app has no Dock icon or menu.
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let args = CommandLine.arguments
Task {
    switch args.dropFirst().first {
    case "windows":
        let pid = args.firstIndex(of: "--exclude-pid").flatMap { i in
            args.indices.contains(i + 1) ? pid_t(args[i + 1]) : nil
        }
        await listWindows(excluding: pid)
        exit(0)
    case "record" where args.count == 4:
        guard let id = UInt32(args[2]) else { fail("Not a window id: \(args[2])") }
        await record(windowID: CGWindowID(id), to: args[3])
    default:
        FileHandle.standardError.write("usage: cueframe-capture windows | record WINDOW_ID OUT.mov\n".data(using: .utf8)!)
        exit(64)
    }
}
app.run()

// Click-to-pixels latency benchmark driver using ScreenCaptureKit + CGEvent.
// Measures:
//   - list_ms:         first frame where the message-list ROI changes
//   - reader_first_ms: first frame where the reader-pane ROI changes
//   - reader_settle_ms: last frame where the reader-pane ROI changes before
//                      remaining unchanged for --settle-ms (default 100 ms)
//
// Build on macOS (13+):
//   swiftc -O -framework ScreenCaptureKit -framework CoreMedia -framework CoreVideo \
//          -framework CoreGraphics -framework AppKit -framework ImageIO \
//          scripts/click-latency/measure.swift -o /tmp/click-measure

import AppKit
import CoreGraphics
import CoreMedia
import CoreVideo
import Foundation
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers

struct RectArg {
    let x: Int
    let y: Int
    let w: Int
    let h: Int
}

struct Options {
    var listRect: RectArg = RectArg(x: 0, y: 0, w: 0, h: 0)
    var readerRect: RectArg = RectArg(x: 0, y: 0, w: 0, h: 0)
    var focusClick: CGPoint? = nil
    var count: Int = 60
    var key: String = "down" // "down" or "up"
    var settleMs: Double = 100.0
    var timeoutMs: Double = 4000.0
    var pauseMs: Double = 120.0
    var targetFps: Int = 120
    var pixelThreshold: Int = 10
    var minChangedPixels: Int = 40
    var outputPath: String? = nil
    var dumpDir: String? = nil
    var probeOnly: Bool = false
    var rewindCount: Int = 0
    var rewindDelayMs: Double = 40.0
    var startIndex: Int = 1
    var traceFrames: Bool = false
}

struct StepRecord: Codable {
    let step: Int
    let index_from_top: Int
    let post_epoch_ms: Double
    let post_host_s: Double
    let list_pts_ms: Double?
    let list_wall_ms: Double?
    let reader_first_pts_ms: Double?
    let reader_first_wall_ms: Double?
    let reader_settle_pts_ms: Double?
    let reader_settle_wall_ms: Double?
    let reader_frames_changed: Int
    let total_complete_frames: Int
    let timed_out: Bool
    let first_reader_diff_px: Int
    let settle_reader_diff_px: Int
}

struct RunHeader: Codable {
    let type: String
    let display_width_pt: Int
    let display_height_pt: Int
    let backing_scale: Double
    let reported_refresh_hz: Double
    let requested_fps: Int
    let list_rect: [Int]
    let reader_rect: [Int]
    let settle_ms: Double
    let count: Int
    let key: String
    let pixel_threshold: Int
    let min_changed_pixels: Int
    let screen_recording_preflight: Bool
    let accessibility_trusted: Bool
}

func parseRect(_ s: String) -> RectArg? {
    let parts = s.split(separator: ",").compactMap { Int($0.trimmingCharacters(in: .whitespaces)) }
    guard parts.count == 4, parts[2] > 0, parts[3] > 0 else { return nil }
    return RectArg(x: parts[0], y: parts[1], w: parts[2], h: parts[3])
}

func parsePoint(_ s: String) -> CGPoint? {
    let parts = s.split(separator: ",").compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }
    guard parts.count == 2 else { return nil }
    return CGPoint(x: parts[0], y: parts[1])
}

func parseArgs() -> Options {
    var opts = Options()
    let args = CommandLine.arguments
    var i = 1
    while i < args.count {
        let arg = args[i]
        func nextVal() -> String {
            i += 1
            guard i < args.count else {
                fputs("Missing value for \(arg)\n", stderr)
                exit(2)
            }
            return args[i]
        }
        switch arg {
        case "--list-rect":
            guard let r = parseRect(nextVal()) else {
                fputs("Invalid --list-rect x,y,w,h\n", stderr); exit(2)
            }
            opts.listRect = r
        case "--reader-rect":
            guard let r = parseRect(nextVal()) else {
                fputs("Invalid --reader-rect x,y,w,h\n", stderr); exit(2)
            }
            opts.readerRect = r
        case "--focus-click":
            guard let p = parsePoint(nextVal()) else {
                fputs("Invalid --focus-click x,y\n", stderr); exit(2)
            }
            opts.focusClick = p
        case "--count":
            opts.count = Int(nextVal()) ?? 60
        case "--key":
            opts.key = nextVal()
        case "--settle-ms":
            opts.settleMs = Double(nextVal()) ?? 100.0
        case "--timeout-ms":
            opts.timeoutMs = Double(nextVal()) ?? 4000.0
        case "--pause-ms":
            opts.pauseMs = Double(nextVal()) ?? 120.0
        case "--fps":
            opts.targetFps = Int(nextVal()) ?? 120
        case "--pixel-threshold":
            opts.pixelThreshold = Int(nextVal()) ?? 10
        case "--min-changed-pixels":
            opts.minChangedPixels = Int(nextVal()) ?? 40
        case "--output":
            opts.outputPath = nextVal()
        case "--dump-dir":
            opts.dumpDir = nextVal()
        case "--probe-only":
            opts.probeOnly = true
        case "--rewind-up":
            opts.rewindCount = Int(nextVal()) ?? 0
        case "--rewind-delay-ms":
            opts.rewindDelayMs = Double(nextVal()) ?? 40.0
        case "--start-index":
            opts.startIndex = Int(nextVal()) ?? 1
        case "--trace-frames":
            opts.traceFrames = true
        case "--help", "-h":
            print("""
            Usage: click-measure --list-rect x,y,w,h --reader-rect x,y,w,h [options]
              --focus-click x,y       Click once (in logical points) before starting
              --count N               Number of key presses to measure (default 60)
              --key down|up           Key to post (default down)
              --settle-ms MS          Unchanged window for settle (default 100)
              --timeout-ms MS         Max wait per step (default 4000)
              --pause-ms MS           Pause after settle before next step (default 120)
              --fps N                 Target capture Hz (default 120)
              --pixel-threshold N     Per-channel diff threshold 0..255 (default 10)
              --min-changed-pixels N  Minimum changed pixels in ROI (default 40)
              --output PATH           Write JSONL output to PATH (else stdout)
              --dump-dir DIR          Save verification PNG with ROI overlays
              --probe-only            Capture one frame, print display info, and exit
              --rewind-up N           Press Up arrow N times before exiting
              --start-index N         index_from_top of first measured step (default 1)
            """)
            exit(0)
        default:
            fputs("Unknown argument: \(arg)\n", stderr)
            exit(2)
        }
        i += 1
    }
    return opts
}

func hostNowSeconds() -> Double {
    CMClockGetTime(CMClockGetHostTimeClock()).seconds
}

func epochNowMs() -> Double {
    Date().timeIntervalSince1970 * 1000.0
}

func postClick(at point: CGPoint) {
    let move = CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: point, mouseButton: .left)
    let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: point, mouseButton: .left)
    let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: point, mouseButton: .left)
    move?.post(tap: .cghidEventTap)
    usleep(30_000)
    down?.post(tap: .cghidEventTap)
    usleep(25_000)
    up?.post(tap: .cghidEventTap)
}

func postKey(code: CGKeyCode, flags: CGEventFlags = []) {
    let down = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true)
    let up = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false)
    if !flags.isEmpty {
        down?.flags = flags
        up?.flags = flags
    }
    down?.post(tap: .cghidEventTap)
    up?.post(tap: .cghidEventTap)
}

/// Extract a tightly packed BGRA copy of `rect` (in buffer pixel coordinates).
func copyROI(base: UnsafeRawPointer, bytesPerRow: Int, width: Int, height: Int, rect: RectArg) -> [UInt8] {
    let x0 = max(0, min(rect.x, width))
    let y0 = max(0, min(rect.y, height))
    let x1 = max(x0, min(rect.x + rect.w, width))
    let y1 = max(y0, min(rect.y + rect.h, height))
    let rw = x1 - x0
    let rh = y1 - y0
    if rw <= 0 || rh <= 0 { return [] }
    let rowBytes = rw * 4
    var out = [UInt8](repeating: 0, count: rowBytes * rh)
    out.withUnsafeMutableBytes { dstBuf in
        guard let dstBase = dstBuf.baseAddress else { return }
        for row in 0..<rh {
            let src = base.advanced(by: (y0 + row) * bytesPerRow + x0 * 4)
            let dst = dstBase.advanced(by: row * rowBytes)
            memcpy(dst, src, rowBytes)
        }
    }
    return out
}

/// Count how many pixels differ by more than `threshold` on B, G, or R.
/// Samples every pixel (stride 1) for small ROIs or stride 2 for very large ROIs.
func diffPixels(_ a: [UInt8], _ b: [UInt8], threshold: Int, stopAt: Int) -> Int {
    guard a.count == b.count, !a.isEmpty else { return 0 }
    let totalPixels = a.count / 4
    let step = totalPixels > 400_000 ? 2 : 1
    var changed = 0
    a.withUnsafeBufferPointer { pa in
        b.withUnsafeBufferPointer { pb in
            var p = 0
            while p < totalPixels {
                let idx = p * 4
                let db = abs(Int(pa[idx]) - Int(pb[idx]))
                let dg = abs(Int(pa[idx + 1]) - Int(pb[idx + 1]))
                let dr = abs(Int(pa[idx + 2]) - Int(pb[idx + 2]))
                if db > threshold || dg > threshold || dr > threshold {
                    changed += 1
                    if changed >= stopAt {
                        return
                    }
                }
                p += step
            }
        }
    }
    return changed
}

func saveBGRAAsPNG(base: UnsafeRawPointer, bytesPerRow: Int, width: Int, height: Int, listRect: RectArg?, readerRect: RectArg?, to url: URL) {
    let cs = CGColorSpaceCreateDeviceRGB()
    let bitmapInfo = CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue
    guard let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4, space: cs, bitmapInfo: bitmapInfo) else { return }
    if let dst = ctx.data {
        for row in 0..<height {
            memcpy(dst.advanced(by: row * width * 4), base.advanced(by: row * bytesPerRow), width * 4)
        }
    }
    // Draw colored ROI overlays (CoreGraphics y=0 is bottom, invert from top-left).
    ctx.setLineWidth(3.0)
    if let lr = listRect, lr.w > 0, lr.h > 0 {
        ctx.setStrokeColor(red: 0.1, green: 0.9, blue: 0.2, alpha: 1.0)
        ctx.stroke(CGRect(x: lr.x, y: height - lr.y - lr.h, width: lr.w, height: lr.h))
    }
    if let rr = readerRect, rr.w > 0, rr.h > 0 {
        ctx.setStrokeColor(red: 1.0, green: 0.2, blue: 0.2, alpha: 1.0)
        ctx.stroke(CGRect(x: rr.x, y: height - rr.y - rr.h, width: rr.w, height: rr.h))
    }
    guard let cgImage = ctx.makeImage(),
          let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else { return }
    CGImageDestinationAddImage(dest, cgImage, nil)
    CGImageDestinationFinalize(dest)
}

final class CaptureMonitor: NSObject, SCStreamOutput, SCStreamDelegate {
    let lock = NSLock()
    let opts: Options
    let scale: Double

    // Latest captured ROI buffers
    var latestList: [UInt8] = []
    var latestReader: [UInt8] = []
    var latestWidth: Int = 0
    var latestHeight: Int = 0
    var haveFrame: Bool = false
    var dumpedProbe: Bool = false

    // Active step state
    var measuring: Bool = false
    var postHostS: Double = 0
    var baselineList: [UInt8] = []
    var baselineReader: [UInt8] = []
    var committedReader: [UInt8] = []

    var listPtsMs: Double? = nil
    var listWallMs: Double? = nil
    var readerFirstPtsMs: Double? = nil
    var readerFirstWallMs: Double? = nil
    var readerLastPtsMs: Double? = nil
    var readerLastWallMs: Double? = nil
    var readerLastArrivalHostS: Double = 0
    var readerFramesChanged: Int = 0
    var totalCompleteFrames: Int = 0
    var firstReaderDiffPx: Int = 0
    var settleReaderDiffPx: Int = 0

    var dumpNextAs: String? = nil

    init(opts: Options, scale: Double) {
        self.opts = opts
        self.scale = scale
    }

    func scaledRect(_ r: RectArg) -> RectArg {
        // We configure SCStream at 1x display points (width = display.width, height = display.height),
        // so rect coordinates in logical points map 1:1 to buffer pixels!
        return r
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen else { return }
        let arrivalHostS = hostNowSeconds()

        // Inspect frame status
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
           let first = attachments.first,
           let statusRaw = first[.status] as? Int,
           let status = SCFrameStatus(rawValue: statusRaw) {
            if status != .complete {
                return
            }
        }

        guard let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        let pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer).seconds

        CVPixelBufferLockBaseAddress(pixelBuffer, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pixelBuffer, .readOnly) }

        guard let base = CVPixelBufferGetBaseAddress(pixelBuffer) else { return }
        let width = CVPixelBufferGetWidth(pixelBuffer)
        let height = CVPixelBufferGetHeight(pixelBuffer)
        let bytesPerRow = CVPixelBufferGetBytesPerRow(pixelBuffer)

        let lr = scaledRect(opts.listRect)
        let rr = scaledRect(opts.readerRect)

        let listCopy = (lr.w > 0 && lr.h > 0) ? copyROI(base: base, bytesPerRow: bytesPerRow, width: width, height: height, rect: lr) : []
        let readerCopy = (rr.w > 0 && rr.h > 0) ? copyROI(base: base, bytesPerRow: bytesPerRow, width: width, height: height, rect: rr) : []

        lock.lock()
        latestWidth = width
        latestHeight = height
        latestList = listCopy
        latestReader = readerCopy
        haveFrame = true

        if let dumpDir = opts.dumpDir, !dumpedProbe {
            dumpedProbe = true
            let url = URL(fileURLWithPath: dumpDir).appendingPathComponent("probe-overlay.png")
            saveBGRAAsPNG(base: base, bytesPerRow: bytesPerRow, width: width, height: height, listRect: lr, readerRect: rr, to: url)
        }
        if let dumpDir = opts.dumpDir, let name = dumpNextAs {
            dumpNextAs = nil
            let url = URL(fileURLWithPath: dumpDir).appendingPathComponent(name)
            saveBGRAAsPNG(base: base, bytesPerRow: bytesPerRow, width: width, height: height, listRect: lr, readerRect: rr, to: url)
        }

        if measuring && pts >= postHostS {
            totalCompleteFrames += 1
            let ptsMs = (pts - postHostS) * 1000.0
            let wallMs = (arrivalHostS - postHostS) * 1000.0

            if listPtsMs == nil && !baselineList.isEmpty {
                let d = diffPixels(baselineList, listCopy, threshold: opts.pixelThreshold, stopAt: opts.minChangedPixels)
                if d >= opts.minChangedPixels {
                    listPtsMs = ptsMs
                    listWallMs = wallMs
                }
            }

            var rDiff = 0
            if !baselineReader.isEmpty {
                if readerFirstPtsMs == nil {
                    let d = diffPixels(baselineReader, readerCopy, threshold: opts.pixelThreshold, stopAt: opts.minChangedPixels * 4)
                    rDiff = d
                    if d >= opts.minChangedPixels {
                        readerFirstPtsMs = ptsMs
                        readerFirstWallMs = wallMs
                        readerLastPtsMs = ptsMs
                        readerLastWallMs = wallMs
                        readerLastArrivalHostS = arrivalHostS
                        readerFramesChanged = 1
                        firstReaderDiffPx = d
                        settleReaderDiffPx = d
                        committedReader = readerCopy
                    }
                } else {
                    let d = diffPixels(committedReader, readerCopy, threshold: opts.pixelThreshold, stopAt: opts.minChangedPixels * 4)
                    rDiff = d
                    if d >= opts.minChangedPixels {
                        readerLastPtsMs = ptsMs
                        readerLastWallMs = wallMs
                        readerLastArrivalHostS = arrivalHostS
                        readerFramesChanged += 1
                        settleReaderDiffPx = d
                        committedReader = readerCopy
                    }
                }
            }
            if opts.traceFrames {
                let lDiff = baselineList.isEmpty ? 0 : diffPixels(baselineList, listCopy, threshold: opts.pixelThreshold, stopAt: opts.minChangedPixels * 4)
                fputs(String(format: "  frame #%02d pts=%7.1fms wall=%7.1fms list_diff=%3d reader_diff=%3d\n", totalCompleteFrames, ptsMs, wallMs, lDiff, rDiff), stderr)
            }
        }
        lock.unlock()
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        fputs("SCStream stopped with error: \(error)\n", stderr)
    }

    func isReady() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return haveFrame
    }

    func requestDump(name: String) {
        lock.lock()
        dumpNextAs = name
        lock.unlock()
    }

    func beginStep() -> (Double, Double) {
        lock.lock()
        baselineList = latestList
        baselineReader = latestReader
        committedReader = latestReader
        listPtsMs = nil
        listWallMs = nil
        readerFirstPtsMs = nil
        readerFirstWallMs = nil
        readerLastPtsMs = nil
        readerLastWallMs = nil
        readerLastArrivalHostS = 0
        readerFramesChanged = 0
        totalCompleteFrames = 0
        firstReaderDiffPx = 0
        settleReaderDiffPx = 0
        let epochMs = epochNowMs()
        let hostS = hostNowSeconds()
        postHostS = hostS
        measuring = true
        lock.unlock()
        return (epochMs, hostS)
    }

    func pollSettled(settleSec: Double, timeoutSec: Double) -> (done: Bool, timedOut: Bool) {
        let now = hostNowSeconds()
        lock.lock()
        defer { lock.unlock() }
        if now - postHostS >= timeoutSec {
            return (true, true)
        }
        if readerFirstPtsMs != nil && (now - readerLastArrivalHostS) >= settleSec {
            return (true, false)
        }
        return (false, false)
    }

    func finishStep(step: Int, indexFromTop: Int, epochMs: Double, hostS: Double, timedOut: Bool) -> StepRecord {
        lock.lock()
        measuring = false
        let rec = StepRecord(
            step: step,
            index_from_top: indexFromTop,
            post_epoch_ms: epochMs,
            post_host_s: hostS,
            list_pts_ms: listPtsMs,
            list_wall_ms: listWallMs,
            reader_first_pts_ms: readerFirstPtsMs,
            reader_first_wall_ms: readerFirstWallMs,
            reader_settle_pts_ms: timedOut ? nil : readerLastPtsMs,
            reader_settle_wall_ms: timedOut ? nil : readerLastWallMs,
            reader_frames_changed: readerFramesChanged,
            total_complete_frames: totalCompleteFrames,
            timed_out: timedOut,
            first_reader_diff_px: firstReaderDiffPx,
            settle_reader_diff_px: settleReaderDiffPx
        )
        lock.unlock()
        return rec
    }
}

func run() async {
    let opts = parseArgs()
    if let dumpDir = opts.dumpDir {
        try? FileManager.default.createDirectory(atPath: dumpDir, withIntermediateDirectories: true)
    }

    let screenPreflight = CGPreflightScreenCaptureAccess()
    let axTrusted = AXIsProcessTrusted()

    let content: SCShareableContent
    do {
        content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
    } catch {
        fputs("Failed to get SCShareableContent (check Screen Recording permission): \(error)\n", stderr)
        exit(1)
    }

    let mainID = CGMainDisplayID()
    guard let display = content.displays.first(where: { $0.displayID == mainID }) ?? content.displays.first else {
        fputs("No display found\n", stderr)
        exit(1)
    }

    let mode = CGDisplayCopyDisplayMode(display.displayID)
    let refreshHz = mode?.refreshRate ?? 0.0
    let backingScale = Double(NSScreen.main?.backingScaleFactor ?? 1.0)

    let config = SCStreamConfiguration()
    config.width = display.width
    config.height = display.height
    config.pixelFormat = kCVPixelFormatType_32BGRA
    config.minimumFrameInterval = CMTime(value: 1, timescale: Int32(max(1, opts.targetFps)))
    config.queueDepth = 8
    config.showsCursor = false

    let filter = SCContentFilter(display: display, excludingWindows: [])
    let monitor = CaptureMonitor(opts: opts, scale: backingScale)
    let queue = DispatchQueue(label: "click-measure.capture", qos: .userInteractive)
    let stream = SCStream(filter: filter, configuration: config, delegate: monitor)

    do {
        try stream.addStreamOutput(monitor, type: .screen, sampleHandlerQueue: queue)
        try await stream.startCapture()
    } catch {
        fputs("Failed to start SCStream: \(error)\n", stderr)
        exit(1)
    }

    // Wait for the initial frame (up to 3s).
    let waitStart = hostNowSeconds()
    while true {
        if monitor.isReady() { break }
        if hostNowSeconds() - waitStart > 3.0 {
            fputs("Timed out waiting for first SCStream frame\n", stderr)
            try? await stream.stopCapture()
            exit(1)
        }
        try? await Task.sleep(nanoseconds: 10_000_000)
    }

    var outHandle = FileHandle.standardOutput
    if let path = opts.outputPath {
        FileManager.default.createFile(atPath: path, contents: nil)
        if let fh = FileHandle(forWritingAtPath: path) {
            outHandle = fh
        }
    }
    let encoder = JSONEncoder()
    func emit<T: Encodable>(_ value: T) {
        if let data = try? encoder.encode(value) {
            outHandle.write(data)
            outHandle.write(Data("\n".utf8))
        }
    }

    let header = RunHeader(
        type: "header",
        display_width_pt: display.width,
        display_height_pt: display.height,
        backing_scale: backingScale,
        reported_refresh_hz: refreshHz,
        requested_fps: opts.targetFps,
        list_rect: [opts.listRect.x, opts.listRect.y, opts.listRect.w, opts.listRect.h],
        reader_rect: [opts.readerRect.x, opts.readerRect.y, opts.readerRect.w, opts.readerRect.h],
        settle_ms: opts.settleMs,
        count: opts.count,
        key: opts.key,
        pixel_threshold: opts.pixelThreshold,
        min_changed_pixels: opts.minChangedPixels,
        screen_recording_preflight: screenPreflight,
        accessibility_trusted: axTrusted
    )
    emit(header)

    if opts.probeOnly {
        try? await stream.stopCapture()
        return
    }

    if let p = opts.focusClick {
        postClick(at: p)
        try? await Task.sleep(nanoseconds: 300_000_000)
    }

    let (keyCode, keyFlags): (CGKeyCode, CGEventFlags) = {
        switch opts.key {
        case "up": return (126, [])
        case "cmd+down": return (125, .maskCommand)
        case "cmd+up": return (126, .maskCommand)
        default: return (125, [])
        }
    }()
    let isUp = (opts.key == "up" || opts.key == "cmd+up")
    let settleSec = opts.settleMs / 1000.0
    let timeoutSec = opts.timeoutMs / 1000.0
    let pauseNs = UInt64(max(0.0, opts.pauseMs) * 1_000_000.0)

    for step in 0..<opts.count {
        let (epochMs, hostS) = monitor.beginStep()
        postKey(code: keyCode, flags: keyFlags)

        var timedOut = false
        while true {
            let status = monitor.pollSettled(settleSec: settleSec, timeoutSec: timeoutSec)
            if status.done {
                timedOut = status.timedOut
                break
            }
            try? await Task.sleep(nanoseconds: 5_000_000) // 5 ms poll
        }

        let indexFromTop = isUp ? max(0, opts.startIndex - step) : (opts.startIndex + step)
        let record = monitor.finishStep(step: step, indexFromTop: indexFromTop, epochMs: epochMs, hostS: hostS, timedOut: timedOut)
        emit(record)

        if opts.dumpDir != nil && step < 3 {
            monitor.requestDump(name: String(format: "step-%02d-settled.png", step))
        }

        if pauseNs > 0 {
            try? await Task.sleep(nanoseconds: pauseNs)
        }
    }

    if opts.rewindCount > 0 {
        let delayNs = UInt64(max(10.0, opts.rewindDelayMs) * 1_000_000.0)
        for _ in 0..<opts.rewindCount {
            postKey(code: 126, flags: keyFlags) // Up arrow (matching modifier)
            try? await Task.sleep(nanoseconds: delayNs)
        }
    }

    try? await stream.stopCapture()
}

let sem = DispatchSemaphore(value: 0)
Task {
    await run()
    sem.signal()
}
sem.wait()

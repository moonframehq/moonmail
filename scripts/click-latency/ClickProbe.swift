import AppKit
import CoreMedia
import ScreenCaptureKit

// Coordinates refer to a 1x display. Each ROI stays outside window chrome.
final class Probe: NSObject, SCStreamOutput, @unchecked Sendable {
  let regions: [CGRect]
  var hashes: [UInt64] = []
  var frames: [(Double, [UInt64])] = []
  init(_ regions: [CGRect]) { self.regions = regions }
  func stream(
    _ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType
  ) {
    guard let buffer = sample.imageBuffer,
      let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false)
        as? [[SCStreamFrameInfo: Any]],
      let info = attachments.first,
      info[.status] as? Int == SCFrameStatus.complete.rawValue,
      let ticks = info[.displayTime] as? UInt64
    else { return }
    CVPixelBufferLockBaseAddress(buffer, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
    guard let base = CVPixelBufferGetBaseAddress(buffer) else { return }
    let pitch = CVPixelBufferGetBytesPerRow(buffer)
    hashes = regions.map { roi in
      var h: UInt64 = 14_695_981_039_346_656_037
      for y in stride(from: Int(roi.minY), to: Int(roi.maxY), by: 2) {
        let row = base.advanced(by: pitch * y).assumingMemoryBound(to: UInt32.self)
        for x in stride(from: Int(roi.minX), to: Int(roi.maxX), by: 2) {
          h = (h ^ UInt64(row[x])) &* 1_099_511_628_211
        }
      }
      return h
    }
    frames.append((Double(CMClockMakeHostTimeFromSystemUnits(ticks).seconds), hashes))
  }
}

func key(_ code: CGKeyCode, flags: CGEventFlags = []) {
  for down in [true, false] {
    let event = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down)
    event?.flags = flags
    event?.post(tap: .cghidEventTap)
  }
}

@main struct Main {
  static func main() async throws {
    let args = CommandLine.arguments.dropFirst().compactMap(Int.init)
    guard args.count == 10 else {
      fatalError("usage: probe count key listX listY listW listH readerX readerY readerW readerH")
    }
    let content = try await SCShareableContent.excludingDesktopWindows(
      false, onScreenWindowsOnly: true)
    guard let display = content.displays.first else { fatalError("no display") }
    let config = SCStreamConfiguration()
    config.width = display.width
    config.height = display.height
    config.minimumFrameInterval = CMTime(value: 1, timescale: 120)
    config.showsCursor = false
    config.pixelFormat = kCVPixelFormatType_32BGRA
    let rois = [2, 6].map {
      CGRect(x: args[$0], y: args[$0 + 1], width: args[$0 + 2], height: args[$0 + 3])
    }
    guard
      rois.allSatisfy({
        CGRect(x: 0, y: 0, width: display.width, height: display.height).contains($0)
      })
    else { fatalError("ROI exceeds display") }
    let handler = Probe(rois)
    let queue = DispatchQueue(label: "capture")
    let stream = SCStream(
      filter: SCContentFilter(display: display, excludingWindows: []), configuration: config,
      delegate: nil)
    try stream.addStreamOutput(handler, type: .screen, sampleHandlerQueue: queue)
    try await stream.startCapture()
    try await Task.sleep(nanoseconds: 600_000_000)
    print("step,list_ms,reader_ms,last_reader_change_ms")
    for step in 1...args[0] {
      let before = queue.sync {
        handler.frames.removeAll()
        return handler.hashes
      }
      guard before.count == 2 else { fatalError("no capture baseline") }
      let start = CMClockGetTime(CMClockGetHostTimeClock()).seconds
      key(
        CGKeyCode(args[1]), flags: CommandLine.arguments.contains("--command") ? .maskCommand : [])
      try await Task.sleep(nanoseconds: 1_800_000_000)
      let frames = queue.sync { handler.frames }
      var last = before
      var first = [-1.0, -1.0]
      var settled = -1.0
      for (time, hashes) in frames where time >= start {
        let ms = (time - start) * 1000
        for i in 0..<2 where hashes[i] != last[i] {
          if first[i] < 0 { first[i] = ms }
          if i == 1 { settled = ms }
        }
        last = hashes
      }
      print("\(step),\(first[0]),\(first[1]),\(settled<=1700 ? settled : -1)")
    }
    try await stream.stopCapture()
  }
}

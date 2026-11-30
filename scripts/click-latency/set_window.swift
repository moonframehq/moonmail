// Set an application's front window to exact logical screen bounds (X, Y, W, H)
// via macOS Accessibility (AXUIElement), so benchmarked apps run at identical size.
//
// Usage:
//   swiftc -O scripts/click-latency/set_window.swift -o /tmp/set_window
//   /tmp/set_window MailMate 0 30 1280 690
import AppKit
import ApplicationServices

let args = CommandLine.arguments
guard args.count == 6,
      let x = Double(args[2]), let y = Double(args[3]),
      let w = Double(args[4]), let h = Double(args[5]) else {
    fputs("Usage: set_window APP_NAME X Y W H\n", stderr)
    exit(2)
}

let target = args[1]
guard let app = NSWorkspace.shared.runningApplications.first(where: { $0.localizedName == target }) else {
    fputs("App not running: \(target)\n", stderr)
    exit(1)
}

app.activate(options: [.activateAllWindows])
usleep(200_000)

let axApp = AXUIElementCreateApplication(app.processIdentifier)
var winObj: AnyObject?
AXUIElementCopyAttributeValue(axApp, kAXFocusedWindowAttribute as CFString, &winObj)
if winObj == nil {
    var listObj: AnyObject?
    AXUIElementCopyAttributeValue(axApp, kAXWindowsAttribute as CFString, &listObj)
    if let arr = listObj as? [AXUIElement], let first = arr.first {
        winObj = first
    }
}
guard let win = winObj else {
    fputs("No window for \(target)\n", stderr)
    exit(1)
}
let winEl = win as! AXUIElement

var pos = CGPoint(x: x, y: y)
var size = CGSize(width: w, height: h)
if let pv = AXValueCreate(.cgPoint, &pos) {
    AXUIElementSetAttributeValue(winEl, kAXPositionAttribute as CFString, pv)
}
if let sv = AXValueCreate(.cgSize, &size) {
    AXUIElementSetAttributeValue(winEl, kAXSizeAttribute as CFString, sv)
}

var outPos: AnyObject?
var outSize: AnyObject?
AXUIElementCopyAttributeValue(winEl, kAXPositionAttribute as CFString, &outPos)
AXUIElementCopyAttributeValue(winEl, kAXSizeAttribute as CFString, &outSize)
var rp = CGPoint.zero
var rs = CGSize.zero
if let op = outPos { AXValueGetValue(op as! AXValue, .cgPoint, &rp) }
if let os = outSize { AXValueGetValue(os as! AXValue, .cgSize, &rs) }
print("Window \(target): pos=(\(rp.x), \(rp.y)) size=(\(rs.width), \(rs.height))")

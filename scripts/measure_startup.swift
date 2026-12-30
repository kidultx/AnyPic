// Measures the time from spawning the release binary to its first on-screen window,
// using CGWindowListCopyWindowInfo (no Accessibility or Screen Recording needed).
//
// Usage: swift scripts/measure_startup.swift "$PWD/target/release/cpui-spike" 7

import CoreGraphics
import Foundation

let binary = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "target/release/cpui-spike"
let runs = CommandLine.arguments.count > 2 ? (Int(CommandLine.arguments[2]) ?? 5) : 5

func hasWindow(pid: pid_t) -> Bool {
    guard let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] else {
        return false
    }
    return list.contains { window in
        let owner = window[kCGWindowOwnerPID as String] as? Int
        let layer = window[kCGWindowLayer as String] as? Int ?? 0
        return owner == Int(pid) && layer == 0
    }
}

var times: [Double] = []
for run in 1...runs {
    let start = Date()
    let process = Process()
    process.executableURL = URL(fileURLWithPath: binary)
    process.standardOutput = FileHandle.nullDevice
    process.standardError = FileHandle.nullDevice
    do {
        try process.run()
    } catch {
        print("could not launch \(binary): \(error)")
        exit(1)
    }
    var elapsed: Double? = nil
    while Date().timeIntervalSince(start) < 10.0 {
        if hasWindow(pid: process.processIdentifier) {
            elapsed = Date().timeIntervalSince(start)
            break
        }
        usleep(2_000)
    }
    if let elapsed {
        times.append(elapsed)
        print(String(format: "run %d: %.1f ms", run, elapsed * 1000.0))
    } else {
        print("run \(run): no window appeared within 10 s")
    }
    kill(process.processIdentifier, SIGTERM)
    process.waitUntilExit()
    usleep(350_000)
}

if !times.isEmpty {
    let sorted = times.sorted()
    let median = sorted[sorted.count / 2]
    print(String(format: "min %.1f ms | median %.1f ms | max %.1f ms (n=%d)", sorted.first! * 1000.0, median * 1000.0, sorted.last! * 1000.0, times.count))
}

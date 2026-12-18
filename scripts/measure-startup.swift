// Measures time from asking LaunchServices to open 铁墨 until its main window
// is on screen. Screen Recording permission is not needed: only window
// metadata (owner PID and bounds) is read.
import AppKit
import CoreGraphics

let args = CommandLine.arguments
guard args.count >= 2 else {
    print("usage: swift scripts/measure-startup.swift <path-to-app> [iterations]")
    exit(2)
}
let appURL = URL(fileURLWithPath: args[1])
let iterations = args.count >= 3 ? (Int(args[2]) ?? 5) : 5
let dataDir = "/tmp/tiemo-startup-measure-data"
try? FileManager.default.removeItem(atPath: dataDir)

func mainWindowOnScreen(pid: pid_t) -> Bool {
    guard let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] else {
        return false
    }
    for window in windows {
        guard let owner = window[kCGWindowOwnerPID as String] as? Int, owner == Int(pid),
              let bounds = window[kCGWindowBounds as String] as? [String: Any],
              let width = bounds["Width"] as? Double, let height = bounds["Height"] as? Double else {
            continue
        }
        if width >= 600, height >= 400 {
            return true
        }
    }
    return false
}

var samples: [Double] = []
for index in 0..<iterations {
    let configuration = NSWorkspace.OpenConfiguration()
    configuration.createsNewApplicationInstance = true
    configuration.activates = true
    configuration.environment = ["TIEMO_DATA_DIR": dataDir]
    let semaphore = DispatchSemaphore(value: 0)
    let started = DispatchTime.now()
    var launched: NSRunningApplication?
    NSWorkspace.shared.openApplication(at: appURL, configuration: configuration) { app, error in
        if let error = error {
            fputs("launch error: \(error)\n", stderr)
        }
        launched = app
        semaphore.signal()
    }
    semaphore.wait()
    guard let app = launched else {
        print("iteration \(index + 1): failed to launch")
        continue
    }
    var elapsed: Double?
    while DispatchTime.now().uptimeNanoseconds - started.uptimeNanoseconds < 5_000_000_000 {
        if mainWindowOnScreen(pid: app.processIdentifier) {
            elapsed = Double(DispatchTime.now().uptimeNanoseconds - started.uptimeNanoseconds) / 1_000_000.0
            break
        }
        usleep(5_000)
    }
    if let elapsed = elapsed {
        samples.append(elapsed)
        print(String(format: "iteration %d: %.1f ms", index + 1, elapsed))
    } else {
        print("iteration \(index + 1): window did not appear within 5 s")
    }
    app.forceTerminate()
    let waitUntil = Date().addingTimeInterval(2.0)
    while app.isTerminated == false && Date() < waitUntil {
        usleep(20_000)
    }
    usleep(250_000)
}
if !samples.isEmpty {
    let sorted = samples.sorted()
    let average = sorted.reduce(0, +) / Double(sorted.count)
    print(String(format: "min %.1f ms / avg %.1f ms / max %.1f ms", sorted.first!, average, sorted.last!))
}

#!/usr/bin/swift
import Foundation
import AppKit
import CoreGraphics

let args = CommandLine.arguments
let outDir = args.count >= 2 ? args[1] : "demo_output/zeropoint"
let fm = FileManager.default
try? fm.createDirectory(atPath: outDir + "/frames", withIntermediateDirectories: true)
try? fm.createDirectory(atPath: outDir + "/clips", withIntermediateDirectories: true)

let W = 1920
let H = 1080
let FPS = 60
let CLIP_DUR = 5.6
let FRAMES = Int((CLIP_DUR * Double(FPS)).rounded()) // 336 frames

func resolveFFmpeg() -> String {
    for c in ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"] {
        if fm.isExecutableFile(atPath: c) { return c }
    }
    return "ffmpeg"
}
let ffmpegBin = resolveFFmpeg()

func savePNG(_ ctx: CGContext, _ path: String) {
    guard let img = ctx.makeImage() else { fatalError("makeImage failed") }
    let rep = NSBitmapImageRep(cgImage: img)
    guard let data = rep.representation(using: .png, properties: [:]) else { fatalError("png encode failed") }
    try! data.write(to: URL(fileURLWithPath: path))
}

func makeCtx() -> (CGContext, NSMutableData) {
    let byteCount = W * H * 4
    let buf = NSMutableData(length: byteCount)!
    let cs = CGColorSpaceCreateDeviceRGB()
    // Little-endian BGRA (matches FFmpeg `-pix_fmt bgra` natively!)
    let bitmapInfo = CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue
    let ctx = CGContext(
        data: buf.mutableBytes,
        width: W,
        height: H,
        bitsPerComponent: 8,
        bytesPerRow: W * 4,
        space: cs,
        bitmapInfo: bitmapInfo
    )!
    return (ctx, buf)
}

func drawLinearGrad(_ ctx: CGContext, colors: [(CGFloat, CGFloat, CGFloat, CGFloat)], locs: [CGFloat], start: CGPoint, end: CGPoint) {
    let cs = CGColorSpaceCreateDeviceRGB()
    let cgColors = colors.map { CGColor(colorSpace: cs, components: [$0.0, $0.1, $0.2, $0.3])! } as CFArray
    let grad = CGGradient(colorsSpace: cs, colors: cgColors, locations: locs)!
    ctx.drawLinearGradient(grad, start: start, end: end, options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
}

func drawRadialGlow(_ ctx: CGContext, center: CGPoint, r1: CGFloat, c1: (CGFloat, CGFloat, CGFloat, CGFloat), c2: (CGFloat, CGFloat, CGFloat, CGFloat)) {
    let cs = CGColorSpaceCreateDeviceRGB()
    let cgColors = [
        CGColor(colorSpace: cs, components: [c1.0, c1.1, c1.2, c1.3])!,
        CGColor(colorSpace: cs, components: [c2.0, c2.1, c2.2, c2.3])!
    ] as CFArray
    let grad = CGGradient(colorsSpace: cs, colors: cgColors, locations: [0, 1])!
    ctx.drawRadialGradient(grad, startCenter: center, startRadius: 0, endCenter: center, endRadius: r1, options: [])
}

func seededRand(_ seed: inout UInt64) -> CGFloat {
    seed = seed &* 6364136223846793005 &+ 1
    return CGFloat((seed >> 33) & 0xFFFF) / 65535.0
}

// Smoothstep helper for silky ease-in-out motion
func smooth(_ t: CGFloat) -> CGFloat {
    let x = max(0, min(1, t))
    return x * x * (3 - 2 * x)
}

func renderAnimatedClip(mp4Path: String, pngPath: String, drawFrame: (CGContext, CGFloat, CGFloat) -> Void) {
    let pipe = Pipe()
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: ffmpegBin)
    proc.arguments = [
        "-y", "-f", "rawvideo", "-pix_fmt", "bgra",
        "-s", "\(W)x\(H)", "-r", "\(FPS)", "-i", "pipe:0",
        "-c:v", "h264_videotoolbox", "-b:v", "18M", "-g", "120",
        "-r", "\(FPS)", "-pix_fmt", "yuv420p", mp4Path
    ]
    proc.standardInput = pipe
    proc.standardOutput = FileHandle.nullDevice
    proc.standardError = FileHandle.nullDevice
    try! proc.run()

    let (ctx, buf) = makeCtx()
    let fh = pipe.fileHandleForWriting
    let frameSize = W * H * 4
    let midIdx = FRAMES / 2

    for f in 0..<FRAMES {
        let p = CGFloat(f) / CGFloat(FRAMES - 1) // 0.0 -> 1.0
        let tSec = CGFloat(f) / CGFloat(FPS)
        ctx.clear(CGRect(x: 0, y: 0, width: W, height: H))
        drawFrame(ctx, p, tSec)
        if f == midIdx {
            savePNG(ctx, pngPath)
        }
        fh.write(Data(bytesNoCopy: buf.mutableBytes, count: frameSize, deallocator: .none))
    }
    try? fh.close()
    proc.waitUntilExit()
    if proc.terminationStatus != 0 {
        fatalError("ffmpeg raw pipe failed for \(mp4Path) with status \(proc.terminationStatus)")
    }
}

// Precompute stars for Shot 1
var stars: [(CGFloat, CGFloat, CGFloat, CGFloat)] = []
do {
    var seed: UInt64 = 101
    for _ in 0..<180 {
        stars.append((
            seededRand(&seed) * CGFloat(W),
            430 + seededRand(&seed) * CGFloat(H - 430),
            0.8 + seededRand(&seed) * 1.9,
            seededRand(&seed) * 6.28
        ))
    }
}

// 1. Shot 1: Gliding Horizon Reflection Grid + Breathing Solar Core & Monolith
renderAnimatedClip(mp4Path: outDir + "/clips/zp_01_horizon.mp4", pngPath: outDir + "/frames/zp_01_horizon.png") { c, p, t in
    let cx = 1120.0 - p * 44.0
    let sunY = 378.0 + p * 34.0
    drawLinearGrad(
        c,
        colors: [(0.04, 0.06, 0.13, 1), (0.09, 0.14, 0.25, 1), (0.28, 0.18, 0.14, 1), (0.74, 0.44, 0.19, 1)],
        locs: [0.0, 0.35, 0.62, 1.0],
        start: CGPoint(x: 0, y: CGFloat(H)), end: CGPoint(x: 0, y: 360)
    )
    c.saveGState()
    c.clip(to: CGRect(x: 0, y: 0, width: W, height: 380))
    drawLinearGrad(
        c,
        colors: [(0.48, 0.28, 0.15, 1), (0.07, 0.10, 0.16, 1), (0.03, 0.04, 0.08, 1)],
        locs: [0.0, 0.45, 1.0],
        start: CGPoint(x: 0, y: 380), end: CGPoint(x: 0, y: 0)
    )
    c.restoreGState()

    let glowR = 540.0 + sin(t * 1.4) * 38.0
    drawRadialGlow(c, center: CGPoint(x: cx, y: sunY), r1: glowR, c1: (1.0, 0.72, 0.36, 0.85), c2: (1.0, 0.45, 0.15, 0.0))

    for (sx, sy, sr, ph) in stars {
        let alpha = 0.25 + 0.55 * (0.5 + 0.5 * sin(t * 2.2 + ph))
        c.setFillColor(red: 0.92, green: 0.96, blue: 1.0, alpha: alpha)
        c.fillEllipse(in: CGRect(x: sx - p * 18.0, y: sy, width: sr, height: sr))
    }

    // Gliding sub-pixel perspective grid rows advancing toward viewer
    c.setStrokeColor(red: 0.95, green: 0.64, blue: 0.36, alpha: 0.24)
    c.setLineWidth(1.3)
    for i in -12...12 {
        c.move(to: CGPoint(x: cx + CGFloat(i) * 28, y: 380))
        c.addLine(to: CGPoint(x: cx + CGFloat(i) * 175, y: 0))
    }
    let phaseShift = (t * 0.45).truncatingRemainder(dividingBy: 1.0)
    for row in 0..<12 {
        let rFrac = (CGFloat(row) + phaseShift) / 12.0
        let y = 380.0 - pow(rFrac, 1.85) * 380.0
        c.move(to: CGPoint(x: 0, y: y))
        c.addLine(to: CGPoint(x: CGFloat(W), y: y))
    }
    c.strokePath()

    // Monolith scaling smoothly forward
    let mW = 124.0 + p * 22.0
    let mH = 500.0 + p * 50.0
    c.setFillColor(red: 0.04, green: 0.05, blue: 0.08, alpha: 0.96)
    c.fill(CGRect(x: cx - mW * 0.5, y: 340 - p * 8.0, width: mW, height: mH))
    c.setFillColor(red: 0.98, green: 0.68, blue: 0.32, alpha: 0.85 + 0.14 * sin(t * 2.5))
    c.fill(CGRect(x: cx - 3.0, y: 358 - p * 8.0, width: 6, height: mH - 42))
}

// 2. Shot 2: Fluid Prism Refraction & Rotating Concentric Optical Rings
renderAnimatedClip(mp4Path: outDir + "/clips/zp_02_prism.mp4", pngPath: outDir + "/frames/zp_02_prism.png") { c, p, t in
    drawLinearGrad(
        c,
        colors: [(0.05, 0.08, 0.13, 1), (0.09, 0.16, 0.23, 1), (0.14, 0.11, 0.16, 1)],
        locs: [0, 0.55, 1],
        start: CGPoint(x: 0, y: CGFloat(H)), end: CGPoint(x: CGFloat(W), y: 0)
    )
    let sweep = sin(t * 0.9) * 35.0
    drawRadialGlow(c, center: CGPoint(x: 960, y: 540), r1: 680 + sweep, c1: (0.25, 0.78, 0.92, 0.36), c2: (0.0, 0.1, 0.2, 0.0))
    drawRadialGlow(c, center: CGPoint(x: 1240 + p * 70.0, y: 480 + sweep), r1: 520, c1: (0.94, 0.56, 0.26, 0.44), c2: (0.2, 0.05, 0.0, 0.0))

    let ringPhase = (t * 22.0).truncatingRemainder(dividingBy: 95.0)
    for k in 0..<8 {
        let r = 140.0 + CGFloat(k) * 95.0 + ringPhase
        c.setStrokeColor(red: 0.75, green: 0.88, blue: 1.0, alpha: 0.16)
        c.setLineWidth(1.6)
        c.strokeEllipse(in: CGRect(x: 960 - r, y: 540 - r * 0.58, width: r * 2, height: r * 1.16))
    }

    let drift = (p - 0.5) * 44.0
    let topPt = CGPoint(x: 960 + drift, y: 845)
    let rightPt = CGPoint(x: 1265 + drift, y: 310)
    let leftPt = CGPoint(x: 655 + drift, y: 310)

    c.beginPath()
    c.move(to: topPt); c.addLine(to: rightPt); c.addLine(to: leftPt); c.closePath()
    c.setFillColor(red: 0.11, green: 0.19, blue: 0.28, alpha: 0.74)
    c.fillPath()

    c.beginPath()
    c.move(to: topPt); c.addLine(to: rightPt); c.addLine(to: leftPt); c.closePath()
    c.setStrokeColor(red: 0.94, green: 0.62, blue: 0.35, alpha: 0.95)
    c.setLineWidth(5.0)
    c.strokePath()

    c.setLineCap(.round)
    c.setStrokeColor(red: 0.98, green: 0.95, blue: 0.90, alpha: 0.94)
    c.setLineWidth(10)
    c.move(to: CGPoint(x: 0, y: 405 + p * 40.0))
    c.addLine(to: CGPoint(x: 825 + drift, y: 598))
    c.strokePath()

    let rayColors: [(CGFloat, CGFloat, CGFloat)] = [(0.96, 0.42, 0.24), (0.98, 0.74, 0.32), (0.36, 0.88, 0.82), (0.34, 0.62, 0.98)]
    for (idx, col) in rayColors.enumerated() {
        c.setStrokeColor(red: col.0, green: col.1, blue: col.2, alpha: 0.90)
        c.setLineWidth(9)
        let spread = sin(t * 1.3 + CGFloat(idx) * 0.4) * 28.0
        c.move(to: CGPoint(x: 1095 + drift, y: 598))
        c.addLine(to: CGPoint(x: CGFloat(W), y: 710 - CGFloat(idx) * 115 + spread))
        c.strokePath()
    }
}

// 3. Shot 3: Liquid Light Harmonic Telemetry Sine Ribbons at Pure 60 FPS
renderAnimatedClip(mp4Path: outDir + "/clips/zp_03_pulse.mp4", pngPath: outDir + "/frames/zp_03_pulse.png") { c, _, t in
    drawLinearGrad(
        c,
        colors: [(0.04, 0.07, 0.11, 1), (0.06, 0.13, 0.19, 1), (0.03, 0.05, 0.09, 1)],
        locs: [0, 0.5, 1],
        start: CGPoint(x: 0, y: CGFloat(H)), end: CGPoint(x: 0, y: 0)
    )
    drawRadialGlow(c, center: CGPoint(x: 960, y: 540), r1: 750, c1: (0.18, 0.65, 0.72, 0.32), c2: (0.0, 0.0, 0.0, 0.0))

    let motion = t * 2.6
    for wave in 0..<18 {
        let wNorm = CGFloat(wave) / 17.0
        c.beginPath()
        for xPx in stride(from: 0, through: W, by: 10) {
            let x = CGFloat(xPx)
            let xn = x / CGFloat(W)
            let env = sin(xn * .pi)
            let y = 540.0
                + sin(xn * 11.0 + wNorm * 3.1 - motion) * (150.0 + wNorm * 95.0) * env
                + cos(xn * 5.0 - wNorm * 2.0 + motion * 0.65) * 58.0 * env
            if xPx == 0 { c.move(to: CGPoint(x: x, y: y)) }
            else { c.addLine(to: CGPoint(x: x, y: y)) }
        }
        let isWarm = wave % 3 == 0
        c.setStrokeColor(
            red: isWarm ? 0.95 : 0.28,
            green: isWarm ? 0.58 : 0.78,
            blue: isWarm ? 0.30 : 0.88,
            alpha: 0.26 + wNorm * 0.48
        )
        c.setLineWidth(isWarm ? 3.2 : 2.0)
        c.strokePath()
    }
}

// 4. Shot 4: Smooth Dolly Through Brutalist Concrete Skylight Vault
renderAnimatedClip(mp4Path: outDir + "/clips/zp_04_vault.mp4", pngPath: outDir + "/frames/zp_04_vault.png") { c, p, _ in
    drawLinearGrad(
        c,
        colors: [(0.18, 0.17, 0.16, 1), (0.09, 0.09, 0.10, 1), (0.04, 0.04, 0.05, 1)],
        locs: [0, 0.5, 1],
        start: CGPoint(x: 0, y: CGFloat(H)), end: CGPoint(x: 0, y: 0)
    )
    let dolly = p * 0.14
    for depth in 0..<7 {
        let scale = (1.08 - CGFloat(depth) * 0.12) + dolly
        let wBox = 1520.0 * scale
        let hBox = 860.0 * scale
        let x0 = (CGFloat(W) - wBox) * 0.5
        let shade = max(0.05, 0.25 - CGFloat(depth) * 0.03 + dolly * 0.12)
        c.setStrokeColor(red: shade, green: shade * 0.96, blue: shade * 0.92, alpha: 0.92)
        c.setLineWidth(max(4.0, 28.0 * scale))
        c.stroke(CGRect(x: x0, y: 0, width: wBox, height: hBox))
    }

    let beamShift = (p - 0.5) * 190.0
    c.beginPath()
    c.move(to: CGPoint(x: 340 + beamShift * 0.6, y: CGFloat(H)))
    c.addLine(to: CGPoint(x: 680 + beamShift * 0.6, y: CGFloat(H)))
    c.addLine(to: CGPoint(x: 1580 + beamShift, y: 0))
    c.addLine(to: CGPoint(x: 920 + beamShift, y: 0))
    c.closePath()
    c.saveGState()
    c.clip()
    drawLinearGrad(
        c,
        colors: [(1.0, 0.88, 0.65, 0.64), (0.92, 0.64, 0.30, 0.26), (0.1, 0.08, 0.05, 0.0)],
        locs: [0, 0.55, 1],
        start: CGPoint(x: 480 + beamShift * 0.6, y: CGFloat(H)), end: CGPoint(x: 1260 + beamShift, y: 0)
    )
    c.restoreGState()
}

// 5. Shot 5: Rising Golden Dawn Over Minimalist Horizon
renderAnimatedClip(mp4Path: outDir + "/clips/zp_05_dawn.mp4", pngPath: outDir + "/frames/zp_05_dawn.png") { c, p, _ in
    drawLinearGrad(
        c,
        colors: [(0.58, 0.79, 0.94, 1), (0.83, 0.90, 0.95, 1), (0.98, 0.93, 0.82, 1), (0.98, 0.84, 0.62, 1)],
        locs: [0.0, 0.38, 0.72, 1.0],
        start: CGPoint(x: 0, y: CGFloat(H)), end: CGPoint(x: 0, y: 240)
    )
    let sunX = 1360.0 + p * 85.0
    let sunY = 265.0 + smooth(p) * 85.0
    drawRadialGlow(c, center: CGPoint(x: sunX, y: sunY), r1: 680 + p * 80, c1: (1.0, 0.97, 0.86, 0.94), c2: (1.0, 0.90, 0.70, 0.0))

    c.setFillColor(red: 0.72, green: 0.77, blue: 0.82, alpha: 0.95)
    c.fill(CGRect(x: 0, y: 0, width: W, height: 245))
    drawLinearGrad(
        c,
        colors: [(0.98, 0.86, 0.66, 0.68), (0.48, 0.62, 0.74, 0.85)],
        locs: [0, 1],
        start: CGPoint(x: 0, y: 245), end: CGPoint(x: 0, y: 0)
    )

    let ridgeShift = (p - 0.5) * 40.0
    c.beginPath()
    c.move(to: CGPoint(x: 0, y: 245))
    c.addLine(to: CGPoint(x: 420 + ridgeShift, y: 330))
    c.addLine(to: CGPoint(x: 840 + ridgeShift * 0.5, y: 265))
    c.addLine(to: CGPoint(x: 1320 + ridgeShift, y: 345))
    c.addLine(to: CGPoint(x: CGFloat(W), y: 270))
    c.addLine(to: CGPoint(x: CGFloat(W), y: 245))
    c.closePath()
    c.setFillColor(red: 0.25, green: 0.31, blue: 0.39, alpha: 0.55)
    c.fillPath()
}

// 6. Generate 28.0s 48kHz Stereo Analog Ambient Cinema Score (WAV PCM 16-bit)
do {
    let sr = 48000
    let dur = 28.0
    let totalFrames = Int(Double(sr) * dur)
    let wavPath = outDir + "/zeropoint_score.wav"
    var bytes = Data(capacity: 44 + totalFrames * 4)

    func appendLE<T: FixedWidthInteger>(_ val: T) {
        var v = val.littleEndian
        withUnsafeBytes(of: &v) { bytes.append(contentsOf: $0) }
    }
    bytes.append(contentsOf: "RIFF".utf8)
    appendLE(UInt32(36 + totalFrames * 4))
    bytes.append(contentsOf: "WAVE".utf8)
    bytes.append(contentsOf: "fmt ".utf8)
    appendLE(UInt32(16))
    appendLE(UInt16(1))
    appendLE(UInt16(2))
    appendLE(UInt32(sr))
    appendLE(UInt32(sr * 4))
    appendLE(UInt16(4))
    appendLE(UInt16(16))
    bytes.append(contentsOf: "data".utf8)
    appendLE(UInt32(totalFrames * 4))

    let chords: [[Double]] = [
        [146.83, 220.00, 261.63, 349.23],
        [116.54, 174.61, 233.08, 293.66],
        [174.61, 220.00, 261.63, 329.63],
        [130.81, 196.00, 246.94, 329.63],
    ]

    let twoPi = 2.0 * Double.pi
    for n in 0..<totalFrames {
        let t = Double(n) / Double(sr)
        let ci = min(3, Int(t / 7.0))
        let chord = chords[ci]
        let fadeIn = min(1.0, t / 1.8)
        let fadeOut = min(1.0, max(0.0, (dur - t) / 2.6))
        let env = fadeIn * fadeOut

        var l = 0.0
        var r = 0.0
        for (idx, f) in chord.enumerated() {
            let det = 1.0 + 0.0022 * Double(idx - 1)
            let ph1 = twoPi * f * t
            let ph2 = twoPi * (f * det) * t + 0.4
            let s1 = sin(ph1) + 0.18 * sin(2.0 * ph1)
            let s2 = sin(ph2) + 0.18 * sin(2.0 * ph2)
            l += s1 * 0.12
            r += s2 * 0.12
        }

        let beatPos = t.truncatingRemainder(dividingBy: 0.5)
        let pulseEnv = exp(-beatPos * 9.5)
        let subFreq = chord[0] * 0.5
        let pulse = sin(twoPi * subFreq * t) * pulseEnv * 0.24

        let sl = Int16(max(-32767, min(32767, Int(((l + pulse) * env * 0.52) * 32767.0))))
        let srSamp = Int16(max(-32767, min(32767, Int(((r + pulse) * env * 0.52) * 32767.0))))
        appendLE(sl)
        appendLE(srSamp)
    }

    try bytes.write(to: URL(fileURLWithPath: wavPath))
    print("Generated native 60fps Zero Point clips + keyframes + score at \(outDir)")
}

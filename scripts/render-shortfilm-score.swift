import Foundation
import AVFoundation

guard CommandLine.arguments.count >= 2 else {
    fputs("Usage: render-shortfilm-score.swift <out.wav> [duration_s]\n", stderr)
    exit(2)
}

let outPath = CommandLine.arguments[1]
let totalDuration = CommandLine.arguments.count >= 3 ? (Double(CommandLine.arguments[2]) ?? 36.0) : 36.0
let bankURL = URL(fileURLWithPath: "/System/Library/Components/CoreAudio.component/Contents/Resources/gs_instruments.dls")

let sampleRate: Double = 48000.0
let format = AVAudioFormat(standardFormatWithSampleRate: sampleRate, channels: 2)!

let engine = AVAudioEngine()
let piano = AVAudioUnitSampler()
let strings = AVAudioUnitSampler()
let cello = AVAudioUnitSampler()
let harp = AVAudioUnitSampler()
let horn = AVAudioUnitSampler()
let reverb = AVAudioUnitReverb()

reverb.loadFactoryPreset(.largeHall2)
reverb.wetDryMix = 38

engine.attach(piano)
engine.attach(strings)
engine.attach(cello)
engine.attach(harp)
engine.attach(horn)
engine.attach(reverb)

engine.connect(piano, to: reverb, format: format)
engine.connect(strings, to: reverb, format: format)
engine.connect(cello, to: reverb, format: format)
engine.connect(harp, to: reverb, format: format)
engine.connect(horn, to: reverb, format: format)
engine.connect(reverb, to: engine.mainMixerNode, format: format)

piano.overallGain = 5.5
strings.overallGain = -2.0
cello.overallGain = 1.5
harp.overallGain = 2.0
horn.overallGain = -3.5

do {
    try engine.enableManualRenderingMode(.offline, format: format, maximumFrameCount: 4096)
    try engine.start()

    try piano.loadSoundBankInstrument(at: bankURL, program: 0, bankMSB: 0x79, bankLSB: 0)    // Acoustic Grand Piano
    try strings.loadSoundBankInstrument(at: bankURL, program: 49, bankMSB: 0x79, bankLSB: 0) // Slow Strings
    try cello.loadSoundBankInstrument(at: bankURL, program: 42, bankMSB: 0x79, bankLSB: 0)   // Cello
    try harp.loadSoundBankInstrument(at: bankURL, program: 46, bankMSB: 0x79, bankLSB: 0)    // Orchestral Harp
    try horn.loadSoundBankInstrument(at: bankURL, program: 60, bankMSB: 0x79, bankLSB: 0)    // French Horn
} catch {
    fputs("Failed to initialize CoreAudio 5-instrument engine: \(error)\n", stderr)
    exit(1)
}

struct MidiEvent {
    let time: Double
    let action: () -> Void
}

var events: [MidiEvent] = []

func addNote(_ sampler: AVAudioUnitSampler, _ ch: UInt8, _ start: Double, _ note: UInt8, _ vel: UInt8, _ dur: Double) {
    events.append(MidiEvent(time: start) { sampler.startNote(note, withVelocity: vel, onChannel: ch) })
    events.append(MidiEvent(time: start + dur) { sampler.stopNote(note, onChannel: ch) })
}

func addPiano(_ s: Double, _ n: UInt8, _ v: UInt8, _ d: Double) { addNote(piano, 0, s, n, v, d) }
func addString(_ s: Double, _ n: UInt8, _ v: UInt8, _ d: Double) { addNote(strings, 1, s, n, v, d) }
func addCello(_ s: Double, _ n: UInt8, _ v: UInt8, _ d: Double) { addNote(cello, 2, s, n, v, d) }
func addHarp(_ s: Double, _ n: UInt8, _ v: UInt8, _ d: Double) { addNote(harp, 3, s, n, v, d) }
func addHorn(_ s: Double, _ n: UInt8, _ v: UInt8, _ d: Double) { addNote(horn, 4, s, n, v, d) }

func pedal(_ t: Double, _ down: Bool) {
    events.append(MidiEvent(time: t) {
        piano.sendController(64, withValue: down ? 127 : 0, onChannel: 0)
    })
}

// === "SON ISIK" (LAST LIGHT) — 36.0s 7-CUT 3-ACT ORCHESTRAL FILM SCORE ===
// Cut points: 0.00 | 4.70 | 9.40 | 14.10 | 18.70 | 23.50 | 28.70 -> 36.00s

// Shot 1 (0.00 - 4.70s): Dm9 -> Intimate coastal dusk piano motif + Cello D2
pedal(0.00, true)
addCello(0.08, 38, 66, 4.50) // D2
addPiano(0.10, 50, 58, 4.00) // D3
addPiano(0.14, 57, 54, 4.00) // A3
addPiano(0.80, 62, 62, 1.50) // D4
addPiano(1.45, 64, 64, 1.50) // E4
addPiano(2.10, 65, 68, 1.70) // F4
addPiano(2.85, 69, 64, 1.50) // A4
addPiano(3.75, 64, 56, 0.85) // E4
pedal(4.62, false)

// Shot 2 (4.70 - 9.40s): BbMaj7 -> A7sus4 — Keeper climbing stairs, Slow Strings enter gently
pedal(4.70, true)
addCello(4.70, 34, 70, 2.95) // Bb1
addString(4.72, 58, 42, 4.55) // Bb3
addString(4.75, 62, 40, 4.55) // D4
addString(4.78, 65, 42, 4.55) // F4
addPiano(4.70, 46, 62, 2.60) // Bb2
addPiano(5.30, 58, 56, 2.20) // Bb3
addPiano(5.95, 65, 64, 1.40) // F4
addPiano(6.60, 69, 68, 1.40) // A4
addCello(7.70, 45, 68, 1.60) // A2
addPiano(7.75, 57, 60, 1.50) // A3
addPiano(8.35, 64, 62, 0.90) // E4
addPiano(8.85, 67, 64, 0.50) // G4
pedal(9.32, false)

// Shot 3 (9.40 - 14.10s): Gm9 -> A7 — Clockwork gears & tension build with delicate Harp
pedal(9.40, true)
addCello(9.40, 43, 74, 2.50) // G2
addString(9.42, 55, 48, 2.45) // G3
addString(9.45, 62, 46, 2.45) // D4
addString(9.48, 69, 44, 2.45) // A4
addPiano(9.40, 55, 64, 1.80) // G3
addHarp(9.60, 67, 56, 1.20)  // G4
addHarp(10.10, 70, 60, 1.20) // Bb4
addHarp(10.60, 74, 64, 1.20) // D5
addPiano(11.20, 69, 68, 1.10)// A4
// Rising A7 into Ignition at 14.10s
addCello(12.00, 45, 80, 2.00) // A2
addString(12.00, 57, 56, 2.00)// A3
addString(12.02, 61, 52, 2.00)// C#4
addString(12.04, 64, 54, 2.00)// E4
addHarp(12.20, 69, 66, 1.30)  // A4
addHarp(12.75, 73, 70, 1.20)  // C#5
addHarp(13.30, 76, 74, 0.90)  // E5
pedal(14.02, false)

// Shot 4 (14.10 - 18.70s): Fresnel Ignition Climax — French Horn + Full Strings + Harp Glissando
pedal(14.10, true)
addHorn(14.12, 50, 74, 4.10)  // D3
addHorn(14.15, 57, 68, 4.10)  // A3
addCello(14.10, 38, 86, 4.45) // D2
addString(14.10, 50, 64, 4.45)// D3
addString(14.12, 57, 62, 4.45)// A3
addString(14.14, 65, 64, 4.45)// F4
addPiano(14.10, 38, 76, 4.20) // D2
addPiano(14.12, 50, 72, 4.20) // D3
addPiano(14.16, 62, 74, 3.60) // D4
addPiano(14.70, 69, 78, 2.20) // A4
addPiano(15.35, 72, 74, 2.00) // C5
addPiano(16.10, 74, 80, 2.20) // D5
addHarp(14.20, 62, 66, 1.40)
addHarp(14.32, 65, 68, 1.40)
addHarp(14.44, 69, 72, 1.40)
addHarp(14.56, 74, 74, 1.40)
addHarp(14.68, 77, 70, 1.40)
pedal(18.62, false)

// Shot 5 (18.70 - 23.50s): BbMaj7 -> Cadd9 — Golden Beam Slicing Mist Over Dark Waves
pedal(18.70, true)
addCello(18.70, 34, 84, 2.40) // Bb1
addString(18.70, 58, 62, 2.40)// Bb3
addString(18.73, 62, 60, 2.40)// D4
addString(18.75, 69, 60, 2.40)// A4
addHorn(18.75, 53, 70, 2.20)  // F3
addPiano(18.70, 46, 74, 2.20) // Bb2
addPiano(19.30, 65, 72, 1.50) // F4
addPiano(19.95, 69, 76, 1.50) // A4
addPiano(20.55, 74, 74, 1.20) // D5
pedal(21.05, false)

pedal(21.10, true)
addCello(21.10, 36, 86, 2.30) // C2
addString(21.10, 55, 64, 2.30)// G3
addString(21.12, 60, 62, 2.30)// C4
addString(21.14, 67, 62, 2.30)// G4
addHorn(21.15, 55, 72, 2.15)  // G3
addPiano(21.10, 48, 76, 2.15) // C3
addPiano(21.65, 64, 74, 1.40) // E4
addPiano(22.25, 67, 76, 1.20) // G4
addPiano(22.85, 72, 78, 1.10) // C5
pedal(23.42, false)

// Shot 6 (23.50 - 28.70s): Fmaj7 -> C/E -> Asus4 — Wooden Boat Turning Toward Safe Passage
pedal(23.50, true)
addCello(23.50, 41, 78, 2.55) // F2
addString(23.50, 53, 56, 2.55)// F3
addString(23.52, 60, 54, 2.55)// C4
addString(23.54, 64, 56, 2.55)// E4
addPiano(23.50, 53, 68, 2.40) // F3
addHarp(23.65, 69, 64, 1.40)  // A4
addHarp(24.20, 72, 66, 1.40)  // C5
addPiano(24.80, 76, 70, 1.20) // E5
addCello(26.10, 40, 74, 2.50) // E2
addString(26.10, 55, 54, 2.50)// G3
addString(26.12, 60, 56, 2.50)// C4
addString(26.14, 67, 54, 2.50)// G4
addHorn(26.15, 55, 58, 2.30)  // G3 warm glide toward dawn
addPiano(26.10, 52, 66, 2.40) // E3
addPiano(26.85, 72, 68, 1.40) // C5
addPiano(27.60, 74, 70, 1.10) // D5
pedal(28.62, false)

// Shot 7 (28.70 - 36.00s): Luminous Dmaj9 Picardy Third Sunrise Epilogue -> Natural Hall Decay
pedal(28.70, true)
addCello(28.70, 38, 76, 5.40) // D2
addHorn(28.75, 50, 64, 5.00)  // D3
addHorn(28.80, 57, 58, 5.00)  // A3
addString(28.70, 50, 56, 5.40)// D3
addString(28.72, 57, 54, 5.40)// A3
addString(28.74, 66, 56, 5.40)// F#4
addString(28.76, 64, 52, 5.40)// E4
addPiano(28.70, 38, 68, 5.00) // D2
addPiano(28.72, 50, 66, 5.00) // D3
addPiano(28.76, 61, 62, 5.00) // C#4
addPiano(28.80, 66, 66, 5.00) // F#4
addHarp(28.90, 69, 60, 2.20)  // A4
addHarp(29.15, 73, 62, 2.20)  // C#5
addHarp(29.40, 78, 66, 2.40)  // F#5
addPiano(30.40, 76, 62, 3.20) // E5
addPiano(31.80, 74, 60, 3.00) // D5 resting bell tone
pedal(34.20, false)

events.sort { $0.time < $1.time }

let outURL = URL(fileURLWithPath: outPath)
try? FileManager.default.removeItem(at: outURL)

let outSettings: [String: Any] = [
    AVFormatIDKey: kAudioFormatLinearPCM,
    AVSampleRateKey: sampleRate,
    AVNumberOfChannelsKey: 2,
    AVLinearPCMBitDepthKey: 16,
    AVLinearPCMIsFloatKey: false,
    AVLinearPCMIsBigEndianKey: false,
]

let outFile = try AVAudioFile(forWriting: outURL, settings: outSettings, commonFormat: .pcmFormatFloat32, interleaved: false)
let maxChunk: AVAudioFrameCount = 1024
let buffer = AVAudioPCMBuffer(pcmFormat: engine.manualRenderingFormat, frameCapacity: maxChunk)!

let totalFrames = AVAudioFramePosition(totalDuration * sampleRate)
var renderedFrames: AVAudioFramePosition = 0
var evIdx = 0

while renderedFrames < totalFrames {
    let curTime = Double(renderedFrames) / sampleRate
    while evIdx < events.count && events[evIdx].time <= curTime {
        events[evIdx].action()
        evIdx += 1
    }

    var framesToRender = min(maxChunk, AVAudioFrameCount(totalFrames - renderedFrames))
    if evIdx < events.count {
        let nextEvFrame = AVAudioFramePosition((events[evIdx].time - curTime) * sampleRate)
        if nextEvFrame > 0 && nextEvFrame < AVAudioFramePosition(framesToRender) {
            framesToRender = AVAudioFrameCount(nextEvFrame)
        }
    }
    framesToRender = max(1, framesToRender)

    let status = try engine.renderOffline(framesToRender, to: buffer)
    switch status {
    case .success:
        try outFile.write(from: buffer)
        renderedFrames += AVAudioFramePosition(buffer.frameLength)
    case .insufficientDataFromInputNode:
        renderedFrames += AVAudioFramePosition(framesToRender)
    case .cannotDoInCurrentContext:
        usleep(1000)
    case .error:
        fputs("Offline render error\n", stderr)
        exit(1)
    @unknown default:
        exit(1)
    }
}

engine.stop()
print("Rendered CoreAudio 5-instrument film score -> \(outPath) (\(String(format: "%.2f", totalDuration))s)")

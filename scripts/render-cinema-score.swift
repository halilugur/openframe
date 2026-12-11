import Foundation
import AVFoundation

guard CommandLine.arguments.count >= 2 else {
    fputs("Usage: render-cinema-score.swift <out.wav> [duration_s]\n", stderr)
    exit(2)
}

let outPath = CommandLine.arguments[1]
let totalDuration = CommandLine.arguments.count >= 3 ? (Double(CommandLine.arguments[2]) ?? 15.8) : 15.8
let bankURL = URL(fileURLWithPath: "/System/Library/Components/CoreAudio.component/Contents/Resources/gs_instruments.dls")

let sampleRate: Double = 48000.0
let format = AVAudioFormat(standardFormatWithSampleRate: sampleRate, channels: 2)!

let engine = AVAudioEngine()
let piano = AVAudioUnitSampler()
let strings = AVAudioUnitSampler()
let cello = AVAudioUnitSampler()
let reverb = AVAudioUnitReverb()

reverb.loadFactoryPreset(.largeHall2)
reverb.wetDryMix = 36

engine.attach(piano)
engine.attach(strings)
engine.attach(cello)
engine.attach(reverb)

engine.connect(piano, to: reverb, format: format)
engine.connect(strings, to: reverb, format: format)
engine.connect(cello, to: reverb, format: format)
engine.connect(reverb, to: engine.mainMixerNode, format: format)

piano.overallGain = 6.0
strings.overallGain = -1.5
cello.overallGain = 1.5

do {
    try engine.enableManualRenderingMode(.offline, format: format, maximumFrameCount: 4096)
    try engine.start()

    // GM melodic bank: kAUSampler_DefaultMelodicBankMSB (0x79)
    try piano.loadSoundBankInstrument(at: bankURL, program: 0, bankMSB: 0x79, bankLSB: 0)    // Acoustic Grand Piano
    try strings.loadSoundBankInstrument(at: bankURL, program: 49, bankMSB: 0x79, bankLSB: 0) // Slow Strings
    try cello.loadSoundBankInstrument(at: bankURL, program: 42, bankMSB: 0x79, bankLSB: 0)   // Cello
} catch {
    fputs("Failed to initialize CoreAudio SoundFont engine: \(error)\n", stderr)
    exit(1)
}

struct MidiEvent {
    let time: Double
    let action: () -> Void
}

var events: [MidiEvent] = []

func addPiano(_ start: Double, _ note: UInt8, _ vel: UInt8, _ dur: Double) {
    events.append(MidiEvent(time: start) { piano.startNote(note, withVelocity: vel, onChannel: 0) })
    events.append(MidiEvent(time: start + dur) { piano.stopNote(note, onChannel: 0) })
}

func addString(_ start: Double, _ note: UInt8, _ vel: UInt8, _ dur: Double) {
    events.append(MidiEvent(time: start) { strings.startNote(note, withVelocity: vel, onChannel: 1) })
    events.append(MidiEvent(time: start + dur) { strings.stopNote(note, onChannel: 1) })
}

func addCello(_ start: Double, _ note: UInt8, _ vel: UInt8, _ dur: Double) {
    events.append(MidiEvent(time: start) { cello.startNote(note, withVelocity: vel, onChannel: 2) })
    events.append(MidiEvent(time: start + dur) { cello.stopNote(note, onChannel: 2) })
}

func pedal(_ t: Double, _ down: Bool) {
    events.append(MidiEvent(time: t) {
        piano.sendController(64, withValue: down ? 127 : 0, onChannel: 0)
    })
}

// Cinematic progression aligned to our 5 cuts (total ~15.8s):
// Bar 1 (0.00 - 3.30): Dm9  -> D2 cello, intimate felt-like grand piano motif
pedal(0.00, true)
addCello(0.05, 38, 68, 3.10) // D2
addPiano(0.05, 50, 62, 2.8)  // D3
addPiano(0.08, 57, 56, 2.8)  // A3
addPiano(0.11, 64, 58, 2.8)  // E4
addPiano(0.65, 65, 64, 1.4)  // F4
addPiano(1.25, 69, 68, 1.5)  // A4
addPiano(1.85, 64, 58, 1.2)  // E4
addPiano(2.45, 62, 54, 0.8)  // D4
pedal(3.22, false)

// Bar 2 (3.30 - 6.10): BbMaj7 -> lush strings enter gently
pedal(3.30, true)
addCello(3.30, 34, 72, 2.70) // Bb1
addString(3.32, 58, 46, 2.65) // Bb3
addString(3.34, 62, 44, 2.65) // D4
addString(3.36, 65, 44, 2.65) // F4
addPiano(3.30, 46, 64, 2.5)  // Bb2
addPiano(3.34, 58, 58, 2.5)  // Bb3
addPiano(3.90, 65, 62, 1.4)  // F4
addPiano(4.50, 69, 70, 1.4)  // A4
addPiano(5.10, 62, 58, 0.9)  // D4
pedal(6.02, false)

// Bar 3 (6.10 - 8.05): Fadd9 -> punchy rhythm for "SES."
pedal(6.10, true)
addCello(6.10, 41, 78, 1.85) // F2
addString(6.10, 53, 54, 1.85) // F3
addString(6.12, 60, 52, 1.85) // C4
addString(6.14, 67, 50, 1.85) // G4
addPiano(6.10, 53, 70, 1.7)  // F3
addPiano(6.14, 60, 66, 1.7)  // C4
addPiano(6.70, 69, 74, 1.2)  // A4
addPiano(7.30, 67, 68, 0.65) // G4
pedal(7.98, false)

// Bar 4 (8.05 - 9.90): Csus4 -> C -> rising tension for "RENK." into dip-to-black
pedal(8.05, true)
addCello(8.05, 36, 82, 1.75) // C2
addString(8.05, 55, 60, 1.75) // G3
addString(8.07, 60, 58, 1.75) // C4
addString(8.09, 65, 56, 1.75) // F4
addPiano(8.05, 48, 72, 1.6)  // C3
addPiano(8.09, 60, 68, 1.6)  // C4
addPiano(8.65, 65, 72, 0.7)  // F4
addPiano(9.20, 64, 76, 0.65) // E4 resolve
pedal(9.82, false)

// Bar 5 (9.90 - end): Dm9 Istanbul twilight climax & peaceful sustained resolution
pedal(9.90, true)
addCello(9.90, 38, 86, 4.80) // D2
addString(9.90, 50, 64, 4.70) // D3
addString(9.92, 57, 62, 4.70) // A3
addString(9.94, 64, 60, 4.70) // E4
addString(9.96, 65, 58, 4.70) // F4
addPiano(9.90, 38, 74, 4.5)  // D2 deep octave
addPiano(9.92, 50, 70, 4.5)  // D3
addPiano(9.95, 62, 72, 3.8)  // D4
addPiano(10.50, 69, 78, 3.5) // A4
addPiano(11.10, 72, 74, 3.2) // C5
addPiano(11.75, 76, 76, 3.0) // E5
addPiano(12.60, 74, 66, 2.4) // D5 warm resolve
pedal(15.20, false)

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
print("Rendered CoreAudio score -> \(outPath) (\(String(format: "%.2f", totalDuration))s)")

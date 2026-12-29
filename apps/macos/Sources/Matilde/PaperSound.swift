import AVFoundation

/// Quiet synthesized paper cues: a dry tick, a soft page turn, a pocket rustle and a warm
/// completion chime. The waveforms are generated in memory (no bundled audio assets), the
/// player stays completely silent unless the writer turns on Settings → Writing → Paper
/// sounds, and a missing audio device simply means no sound.
enum PaperSound {
    enum Cue: String, CaseIterable {
        case checkboxTick
        case branch
        case stashOpen
        case stashClose
        case sessionComplete
    }

    /// Off by default (UserDefaults stores false for an absent key).
    static func isEnabled(in defaults: UserDefaults = .standard) -> Bool {
        defaults.bool(forKey: SettingKeys.paperSounds)
    }

    static func setEnabled(_ enabled: Bool, in defaults: UserDefaults = .standard) {
        defaults.set(enabled, forKey: SettingKeys.paperSounds)
    }

    static var isEnabled: Bool {
        get { isEnabled(in: .standard) }
        set { setEnabled(newValue) }
    }

    /// Plays one cue when paper sounds are on. Never interrupts writing and never throws.
    @MainActor
    static func play(_ cue: Cue) {
        guard isEnabled else { return }
        PaperSoundPlayer.shared.play(cue)
    }
}

/// Deterministic, quiet in-memory waveforms for each cue. Peaks stay under 0.12 so a cue
/// reads as a dry paper detail rather than an alert.
enum PaperSoundSynthesis {
    static let sampleRate = 44_100.0

    static func samples(for cue: PaperSound.Cue, sampleRate: Double = sampleRate) -> [Float] {
        switch cue {
        case .checkboxTick: return tick(sampleRate: sampleRate)
        case .branch: return pageTurn(sampleRate: sampleRate)
        case .stashOpen: return rustle(sampleRate: sampleRate, rising: true)
        case .stashClose: return rustle(sampleRate: sampleRate, rising: false)
        case .sessionComplete: return chime(sampleRate: sampleRate)
        }
    }

    /// Small deterministic noise source (xorshift), seeded per cue.
    private struct Noise {
        var state: UInt32
        mutating func next() -> Double {
            state ^= state << 13
            state ^= state >> 17
            state ^= state << 5
            return Double(state) / Double(UInt32.max) * 2.0 - 1.0
        }
    }

    /// A short fade at both ends so no cue starts or stops with a click.
    private static func fade(_ t: Double, duration: Double) -> Double {
        let edge = min(0.004, duration / 4)
        let attack = min(1, t / edge)
        let release = min(1, max(0, (duration - t) / edge))
        return attack * release
    }

    /// A dry tick: a fast high sine with a tiny filtered click.
    private static func tick(sampleRate: Double) -> [Float] {
        let duration = 0.05
        let count = Int(duration * sampleRate)
        var noise = Noise(state: 0x9E37_79B9)
        var lowpass = 0.0
        var samples = [Float](repeating: 0, count: count)
        for index in 0..<count {
            let t = Double(index) / sampleRate
            lowpass += (noise.next() - lowpass) * 0.35
            let body = sin(2 * .pi * 1750 * t) * exp(-t / 0.006)
            let click = lowpass * exp(-t / 0.0025)
            samples[index] = Float((body * 0.055 + click * 0.05) * fade(t, duration: duration))
        }
        return samples
    }

    /// A soft page turn: mellow filtered noise swelling once and settling.
    private static func pageTurn(sampleRate: Double) -> [Float] {
        let duration = 0.22
        let count = Int(duration * sampleRate)
        var noise = Noise(state: 0x5A17_9C3B)
        var lowpass = 0.0
        var samples = [Float](repeating: 0, count: count)
        for index in 0..<count {
            let t = Double(index) / sampleRate
            let progress = t / duration
            lowpass += (noise.next() - lowpass) * 0.12
            let envelope = sin(.pi * pow(progress, 0.72)) * 0.9
            samples[index] = Float(lowpass * envelope * 0.075 * fade(t, duration: duration))
        }
        return samples
    }

    /// A pocket rustle: quiet filtered noise that either rises (open) or falls (close).
    private static func rustle(sampleRate: Double, rising: Bool) -> [Float] {
        let duration = 0.13
        let count = Int(duration * sampleRate)
        var noise = Noise(state: rising ? 0x1B87_3593 : 0xC2B2_AE35)
        var lowpass = 0.0
        var samples = [Float](repeating: 0, count: count)
        for index in 0..<count {
            let t = Double(index) / sampleRate
            let progress = t / duration
            lowpass += (noise.next() - lowpass) * 0.16
            let shape = rising ? pow(progress, 1.3) * (1 - progress * 0.55) : pow(1 - progress, 1.4) * (0.45 + progress)
            samples[index] = Float(lowpass * shape * 0.065 * fade(t, duration: duration))
        }
        return samples
    }

    /// A warm two-note chime for the end of a writing session (a quiet major third).
    private static func chime(sampleRate: Double) -> [Float] {
        let duration = 0.46
        let count = Int(duration * sampleRate)
        var samples = [Float](repeating: 0, count: count)
        for index in 0..<count {
            let t = Double(index) / sampleRate
            var value = 0.0
            for (start, frequency, level, decay) in [(0.0, 523.25, 0.05, 0.10), (0.14, 659.25, 0.045, 0.13)] {
                let local = t - start
                guard local >= 0 else { continue }
                let attack = min(1, local / 0.012)
                value += sin(2 * .pi * frequency * local) * exp(-local / decay) * level * attack
            }
            samples[index] = Float(value * fade(t, duration: duration))
        }
        return samples
    }
}

/// One lazy AVAudioEngine player shared by the app. Buffers are built once per cue and
/// scheduled with .interrupts so rapid ticks never stack up.
@MainActor
private final class PaperSoundPlayer {
    static let shared = PaperSoundPlayer()
    private let engine = AVAudioEngine()
    private let node = AVAudioPlayerNode()
    private var attached = false
    private var buffers: [PaperSound.Cue: AVAudioPCMBuffer] = [:]

    func play(_ cue: PaperSound.Cue) {
        guard let buffer = buffer(for: cue) else { return }
        do {
            if !attached {
                engine.attach(node)
                engine.connect(node, to: engine.mainMixerNode, format: buffer.format)
                engine.prepare()
                attached = true
            }
            if !engine.isRunning { try engine.start() }
            if !node.isPlaying { node.play() }
            node.scheduleBuffer(buffer, at: nil, options: .interrupts, completionHandler: nil)
        } catch {
            // An unavailable output device stays silent; paper sounds are a nicety.
        }
    }

    private func buffer(for cue: PaperSound.Cue) -> AVAudioPCMBuffer? {
        if let existing = buffers[cue] { return existing }
        let rate = PaperSoundSynthesis.sampleRate
        guard let format = AVAudioFormat(standardFormatWithSampleRate: rate, channels: 1) else { return nil }
        let samples = PaperSoundSynthesis.samples(for: cue, sampleRate: rate)
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(samples.count)) else { return nil }
        buffer.frameLength = AVAudioFrameCount(samples.count)
        samples.withUnsafeBufferPointer { source in
            guard let base = source.baseAddress, let channel = buffer.floatChannelData?[0] else { return }
            channel.update(from: base, count: samples.count)
        }
        buffers[cue] = buffer
        return buffer
    }
}


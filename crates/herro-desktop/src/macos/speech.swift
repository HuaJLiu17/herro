// Apple's on-device speech model is a Swift-only API. This file is the whole
// Swift side of Herro: it takes 16 kHz mono samples and returns text. Every
// rule about when to listen, what to keep and where text goes lives in Rust.
import AVFAudio
import CoreMedia
import Foundation
import Speech

private struct BridgeError: Error, CustomStringConvertible {
    let description: String
    init(_ text: String) { description = text }
}

/// Runs async work from a plain Rust thread, which may block. Never call these
/// entry points from the main thread or from Swift's own task threads.
private final class Box<T>: @unchecked Sendable {
    var result: Result<T, Error> = .failure(BridgeError("speech request timed out"))
}

private func wait<T: Sendable>(_ seconds: Double, _ work: @escaping @Sendable () async throws -> T) -> Result<T, Error> {
    let done = DispatchSemaphore(value: 0)
    let box = Box<T>()
    let task = Task.detached(priority: .userInitiated) {
        let result: Result<T, Error>
        do { result = .success(try await work()) } catch { result = .failure(error) }
        box.result = result
        done.signal()
    }
    if done.wait(timeout: .now() + seconds) == .timedOut {
        task.cancel()
        return .failure(BridgeError("speech request timed out"))
    }
    return box.result
}

/// Apple ships two English models. "apple_speech" is Herro's default because it
/// punctuates better. "apple_dictation" can be nudged toward names it is given,
/// which "apple_speech" ignores.
private enum Model {
    case dictation(DictationTranscriber)
    case speech(SpeechTranscriber)

    init(_ model: String, _ language: String) async throws {
        let wanted = Locale(identifier: language.isEmpty || language == "auto" ? "en-US" : language)
        if model != "apple_dictation" {
            guard SpeechTranscriber.isAvailable else { throw BridgeError("this Mac does not support Apple's speech model") }
            guard let match = await SpeechTranscriber.supportedLocale(equivalentTo: wanted) else {
                throw BridgeError("Apple's speech model does not support \(language)")
            }
            _ = try await AssetInventory.reserve(locale: match)
            self = .speech(SpeechTranscriber(locale: match, preset: .transcription))
        } else {
            guard let match = await DictationTranscriber.supportedLocale(equivalentTo: wanted) else {
                throw BridgeError("Apple's dictation model does not support \(language)")
            }
            _ = try await AssetInventory.reserve(locale: match)
            self = .dictation(DictationTranscriber(locale: match, preset: .longDictation))
        }
    }

    var module: any SpeechModule {
        switch self {
        case .dictation(let module): return module
        case .speech(let module): return module
        }
    }

    func text() async throws -> String {
        var text = ""
        switch self {
        case .dictation(let module): for try await result in module.results { text += String(result.text.characters) }
        case .speech(let module): for try await result in module.results { text += String(result.text.characters) }
        }
        return text
    }
}

private func transcribe(_ samples: [Float], _ model: String, _ language: String, _ words: [String]) async throws -> String {
    let chosen = try await Model(model, language)
    let module = chosen.module
    guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module]),
        let source = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false),
        let input = AVAudioPCMBuffer(pcmFormat: source, frameCapacity: AVAudioFrameCount(samples.count))
    else { throw BridgeError("Apple's speech model is not ready") }
    input.frameLength = AVAudioFrameCount(samples.count)
    samples.withUnsafeBufferPointer { input.floatChannelData![0].update(from: $0.baseAddress!, count: samples.count) }

    var buffer = input
    if format != source {
        guard let converter = AVAudioConverter(from: source, to: format) else {
            throw BridgeError("cannot convert audio for Apple's speech model")
        }
        let frames = Double(samples.count) * format.sampleRate / 16_000 + 1024
        buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames))!
        var sent = false
        var failure: NSError?
        converter.convert(to: buffer, error: &failure) { _, status in
            if sent { status.pointee = .endOfStream; return nil }
            sent = true
            status.pointee = .haveData
            return input
        }
        if let failure { throw failure }
    }

    // Keep the model in memory between dictations, or each one pays to load it.
    let analyzer = SpeechAnalyzer(
        modules: [module],
        options: .init(priority: .userInitiated, modelRetention: .processLifetime))
    if !words.isEmpty {
        let context = AnalysisContext()
        context.contextualStrings[.general] = words
        try await analyzer.setContext(context)
    }
    let reader = Task { try await chosen.text() }
    let (stream, feed) = AsyncStream<AnalyzerInput>.makeStream()
    do {
        try await analyzer.start(inputSequence: stream)
        feed.yield(AnalyzerInput(buffer: buffer))
        feed.finish()
        try await analyzer.finalizeAndFinishThroughEndOfInput()
    } catch {
        reader.cancel()
        throw error
    }
    return try await reader.value.trimmingCharacters(in: .whitespacesAndNewlines)
}

/// Returns 0 when the model is installed and loaded. It never starts a download.
@_cdecl("herro_speech_prepare")
public func herroSpeechPrepare(
    _ model: UnsafePointer<CChar>, _ language: UnsafePointer<CChar>,
    _ message: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>
) -> Int32 {
    let model = String(cString: model)
    let language = String(cString: language)
    let result = wait(30) { () async throws -> String in
        let chosen = try await Model(model, language)
        guard await AssetInventory.status(forModules: [chosen.module]) == .installed else {
            throw BridgeError("Apple's speech model for this language is not on this Mac yet")
        }
        // A short silent clip loads the model, so the first dictation is fast.
        _ = try await transcribe([Float](repeating: 0, count: 8_000), model, language, [])
        return "ready"
    }
    return finish(result, message)
}

/// `words` holds newline-separated names the model should expect. On success
/// `message` holds the transcript; otherwise it holds the reason.
@_cdecl("herro_speech_transcribe")
public func herroSpeechTranscribe(
    _ samples: UnsafePointer<Float>, _ count: Int, _ model: UnsafePointer<CChar>, _ language: UnsafePointer<CChar>,
    _ words: UnsafePointer<CChar>, _ message: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>
) -> Int32 {
    let audio = Array(UnsafeBufferPointer(start: samples, count: count))
    let model = String(cString: model)
    let language = String(cString: language)
    let hints = String(cString: words).split(separator: "\n").map(String.init)
    return finish(wait(60) { try await transcribe(audio, model, language, hints) }, message)
}

private func finish(_ result: Result<String, Error>, _ message: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>) -> Int32 {
    switch result {
    case .success(let text): message.pointee = strdup(text); return 0
    case .failure(let error): message.pointee = strdup("\(error)"); return 1
    }
}

@_cdecl("herro_speech_free")
public func herroSpeechFree(_ text: UnsafeMutablePointer<CChar>?) { free(text) }

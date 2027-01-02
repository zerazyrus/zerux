// Adapted from AppleTranscriptionImpl.swift in @react-native-ai/apple (MIT, Callstack).
import AVFoundation
import Foundation
import Speech

@available(iOS 26, macOS 26, *)
enum AppleSpeechEngine {
  enum Failure: LocalizedError {
    case unavailable
    case unsupportedLocale(String)
    case unknownAssetStatus

    var errorDescription: String? {
      switch self {
      case .unavailable: return "Speech transcription is not available."
      case .unsupportedLocale(let locale): return "Locale not supported: \(locale)"
      case .unknownAssetStatus: return "Unknown asset inventory status."
      }
    }
  }

  static var isAvailable: Bool { SpeechTranscriber.isAvailable }

  static func supportedLocales() async throws -> [String] {
    try requireAvailable()
    let transcribed = await SpeechTranscriber.supportedLocales
    let dictated = await DictationTranscriber.supportedLocales
    return Set((transcribed + dictated).map { $0.identifier(.bcp47) }).sorted()
  }

  private static func requireAvailable() throws {
    guard isAvailable else {
      throw Failure.unavailable
    }
  }

  /// What listens for one language, and the final texts it hears.
  private struct Listener {
    let locale: Locale
    let module: any SpeechModule
    let texts: @Sendable () async throws -> [String]
  }

  /// SpeechTranscriber is the better model, DictationTranscriber knows more languages.
  private static func listener(for identifier: String) async throws -> Listener {
    let wanted = Locale(identifier: identifier)
    if let locale = await SpeechTranscriber.supportedLocale(equivalentTo: wanted) {
      let transcriber = SpeechTranscriber(locale: locale, preset: .transcription)
      return Listener(locale: locale, module: transcriber) { try await finalTexts(transcriber.results) }
    }
    if let locale = await DictationTranscriber.supportedLocale(equivalentTo: wanted) {
      let transcriber = DictationTranscriber(locale: locale, preset: .longDictation)
      return Listener(locale: locale, module: transcriber) { try await finalTexts(transcriber.results) }
    }
    throw Failure.unsupportedLocale(identifier)
  }

  private static func finalTexts<Results: AsyncSequence>(_ results: Results) async throws -> [String]
  where Results.Element: SpeechModuleResult & Transcribed {
    var texts: [String] = []
    for try await result in results where result.isFinal {
      let text = String(result.text.characters).trimmingCharacters(in: .whitespacesAndNewlines)
      if !text.isEmpty { texts.append(text) }
    }
    return texts
  }

  static func prepare(_ identifier: String) async throws -> String {
    try requireAvailable()
    let listener = try await listener(for: identifier)
    switch await AssetInventory.status(forModules: [listener.module]) {
    case .installed:
      break
    case .supported, .downloading:
      if let request = try await AssetInventory.assetInstallationRequest(supporting: [listener.module]) {
        try await request.downloadAndInstall()
      }
    case .unsupported:
      throw Failure.unsupportedLocale(identifier)
    @unknown default:
      throw Failure.unknownAssetStatus
    }
    return listener.locale.identifier(.bcp47)
  }

  static func transcribe(_ identifier: String, file: URL) async throws -> String {
    try requireAvailable()
    guard file.isFileURL else { throw CocoaError(.fileReadUnsupportedScheme) }
    let audioFile = try AVAudioFile(forReading: file)
    let listener = try await listener(for: identifier)
    let analyzer = SpeechAnalyzer(modules: [listener.module])
    let collector = Task { try await listener.texts() }
    do {
      if let lastSampleTime = try await analyzer.analyzeSequence(from: audioFile) {
        try await analyzer.finalizeAndFinish(through: lastSampleTime)
      } else {
        await analyzer.cancelAndFinishNow()
      }
      return try await collector.value.joined(separator: " ")
    } catch {
      collector.cancel()
      await analyzer.cancelAndFinishNow()
      _ = try? await collector.value
      throw error
    }
  }
}

@available(iOS 26, macOS 26, *)
private protocol Transcribed {
  var text: AttributedString { get }
}

@available(iOS 26, macOS 26, *)
extension SpeechTranscriber.Result: Transcribed {}

@available(iOS 26, macOS 26, *)
extension DictationTranscriber.Result: Transcribed {}

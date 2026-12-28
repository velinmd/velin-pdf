// Compile with swiftc tools/vision.swift -o target/vision
import Foundation
import Vision
import CoreGraphics

struct Box: Encodable {
    let x0, y0, x1, y1: CGFloat
}
struct Word: Encodable {
    let text: String
    let bounds: Box
}

func recognize() throws -> [Word] {
    let args = CommandLine.arguments
    guard args.count == 3, let width = Int(args[1]), let height = Int(args[2]),
          (1...8192).contains(width), (1...8192).contains(height) else {
        throw CocoaError(.fileReadInvalidFileName)
    }
    let bytes = FileHandle.standardInput.readDataToEndOfFile()
    guard bytes.count == width * height * 4,
          let provider = CGDataProvider(data: bytes as CFData),
          let image = CGImage(width: width, height: height, bitsPerComponent: 8,
              bitsPerPixel: 32, bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
              bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
              provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    else { throw CocoaError(.fileReadCorruptFile) }
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.automaticallyDetectsLanguage = true
    try VNImageRequestHandler(cgImage: image, options: [:]).perform([request])
    var words = [Word]()
    for line in request.results ?? [] {
        guard let candidate = line.topCandidates(1).first else { continue }
        for word in candidate.string.split(whereSeparator: { $0.isWhitespace }) {
            guard let box = try candidate.boundingBox(for: word.startIndex..<word.endIndex)?
                .boundingBox.intersection(CGRect(x: 0, y: 0, width: 1, height: 1)),
                !box.isEmpty else { continue }
            words.append(Word(text: String(word), bounds: Box(
                x0: box.minX, y0: 1 - box.maxY, x1: box.maxX, y1: 1 - box.minY)))
        }
    }
    return words
}

do {
    FileHandle.standardOutput.write(try JSONEncoder().encode(recognize()))
} catch {
    FileHandle.standardError.write(Data(error.localizedDescription.utf8))
    exit(1)
}

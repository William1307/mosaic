import AppKit
import CoreMedia
import MosaicCore
import VideoToolbox

/// Video without Apollo: paints every window's canvas rectangle in its own colour, with its title and
/// id, encodes the canvas with VideoToolbox and hands the frames over shaped like moonlight's
/// (VideoFrame), so the fake host exercises the real decode and crop path (ADR-0006).
final class SyntheticVideo {
    private let canvas: Size
    private let session: VTCompressionSession
    private let queue = DispatchQueue(label: "mosaic.synthetic-video")
    private let onFrame: (VideoFrame) -> Void

    init?(canvas: Size, onFrame: @escaping (VideoFrame) -> Void) {
        let spec: [CFString: Any] = [kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder: true]
        let input: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
            kCVPixelBufferIOSurfacePropertiesKey: [CFString: Any](),
        ]
        var made: VTCompressionSession?
        let status = VTCompressionSessionCreate(
            allocator: nil, width: Int32(canvas.width), height: Int32(canvas.height),
            codecType: kCMVideoCodecType_HEVC, encoderSpecification: spec as CFDictionary,
            imageBufferAttributes: input as CFDictionary, compressedDataAllocator: nil,
            outputCallback: nil, refcon: nil, compressionSessionOut: &made)
        guard status == noErr, let made else {
            mosaicLog("synthetic video: no HEVC encoder for \(canvas.width)x\(canvas.height) (\(status))")
            return nil
        }
        VTSessionSetProperty(made, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        VTSessionSetProperty(made, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
        self.canvas = canvas
        session = made
        self.onFrame = onFrame
    }

    deinit {
        VTCompressionSessionInvalidate(session)
    }

    /// The colour a window is painted in. tools/snap.sh computes the same (hsv, sRGB) to check crops.
    static func color(for id: UInt64) -> CGColor {
        // Golden-ratio hue steps: consecutive ids (a window and its dialog) get very different colours.
        let hue = (Double(id % 10_000) * 0.618_033_988_75).truncatingRemainder(dividingBy: 1)
        return NSColor(colorSpace: .sRGB, hue: hue, saturation: 0.6, brightness: 0.7, alpha: 1).cgColor
    }

    /// Paint and encode one frame of `windows` (asynchronously).
    func render(_ windows: [RemoteWindow]) {
        queue.async { [self] in
            guard let pool = VTCompressionSessionGetPixelBufferPool(session) else { return }
            var buffer: CVPixelBuffer?
            CVPixelBufferPoolCreatePixelBuffer(nil, pool, &buffer)
            guard let buffer else { return }
            paint(windows, into: buffer)
            let now = CMClockGetTime(CMClockGetHostTimeClock())
            VTCompressionSessionEncodeFrame(
                session, imageBuffer: buffer, presentationTimeStamp: now, duration: .invalid,
                frameProperties: nil, infoFlagsOut: nil
            ) { [self] status, _, sample in
                guard status == noErr, let sample, let frame = Self.videoFrame(from: sample) else { return }
                queue.async { self.onFrame(frame) }
            }
        }
    }

    private func paint(_ windows: [RemoteWindow], into buffer: CVPixelBuffer) {
        CVPixelBufferLockBaseAddress(buffer, [])
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        guard let ctx = CGContext(
            data: CVPixelBufferGetBaseAddress(buffer), width: canvas.width, height: canvas.height,
            bitsPerComponent: 8, bytesPerRow: CVPixelBufferGetBytesPerRow(buffer),
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
        ) else { return }
        ctx.translateBy(x: 0, y: CGFloat(canvas.height)) // canvas: origin top-left, y down
        ctx.scaleBy(x: 1, y: -1)
        ctx.setFillColor(.black)
        ctx.fill(CGRect(x: 0, y: 0, width: canvas.width, height: canvas.height))

        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: true)
        let style = NSMutableParagraphStyle()
        style.alignment = .center
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedSystemFont(ofSize: 24, weight: .regular),
            .foregroundColor: NSColor.white,
            .paragraphStyle: style,
        ]
        for w in windows {
            let r = CGRect(x: w.rect.x, y: w.rect.y, width: w.rect.width, height: w.rect.height)
            ctx.setFillColor(Self.color(for: w.id))
            ctx.fill(r)
            let owner = w.owner.map { " owner \($0)" } ?? ""
            let text = "\(w.title.isEmpty ? "(untitled)" : w.title)\n\(w.process) · id \(w.id) · \(w.kind.rawValue)\(owner)"
            // Text sits in the top quarter so the centre stays a flat colour for snap.sh to sample.
            (text as NSString).draw(in: r.insetBy(dx: 8, dy: 8).divided(atDistance: r.height / 4, from: .minYEdge).slice,
                                    withAttributes: attrs)
        }
        NSGraphicsContext.restoreGraphicsState()
    }

    /// Encoder output (length-prefixed, parameter sets in the format description) → Annex B VideoFrame.
    private static func videoFrame(from sample: CMSampleBuffer) -> VideoFrame? {
        guard let block = CMSampleBufferGetDataBuffer(sample), let fmt = CMSampleBufferGetFormatDescription(sample) else { return nil }
        var data = Data(count: CMBlockBufferGetDataLength(block))
        let copied = data.withUnsafeMutableBytes {
            CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: $0.count, destination: $0.baseAddress!)
        }
        guard copied == noErr, let annexB = AnnexB.fromLengthPrefixed(data) else { return nil }

        let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[CFString: Any]]
        let isKeyFrame = !(attachments?.first?[kCMSampleAttachmentKey_NotSync] as? Bool ?? false)
        var sets: [Data] = []
        if isKeyFrame {
            var count = 0
            CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fmt, parameterSetIndex: 0, parameterSetPointerOut: nil,
                                                               parameterSetSizeOut: nil, parameterSetCountOut: &count, nalUnitHeaderLengthOut: nil)
            for i in 0..<count {
                var p: UnsafePointer<UInt8>?
                var size = 0
                CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fmt, parameterSetIndex: i, parameterSetPointerOut: &p,
                                                                   parameterSetSizeOut: &size, parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil)
                if let p { sets.append(Data(bytes: p, count: size)) }
            }
        }
        return VideoFrame(codec: .hevc, parameterSets: sets, annexB: annexB)
    }
}

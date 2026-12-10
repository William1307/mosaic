import CoreMedia
import CoreVideo
import Metal
import MosaicCore
import VideoToolbox

/// A decoded canvas frame. Holding it keeps the pixel buffer (and so the texture) alive.
final class DecodedFrame: @unchecked Sendable { // immutable
    let texture: MTLTexture
    let pixelBuffer: CVPixelBuffer
    private let backing: CVMetalTexture

    init(texture: MTLTexture, pixelBuffer: CVPixelBuffer, backing: CVMetalTexture) {
        self.texture = texture
        self.pixelBuffer = pixelBuffer
        self.backing = backing
    }

    /// One BGRA pixel at canvas (x, y), read on the CPU (debug probe only).
    func pixel(_ x: Int, _ y: Int) -> MoveProbe.Pixel? {
        guard x >= 0, y >= 0, x < CVPixelBufferGetWidth(pixelBuffer), y < CVPixelBufferGetHeight(pixelBuffer) else { return nil }
        CVPixelBufferLockBaseAddress(pixelBuffer, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pixelBuffer, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddress(pixelBuffer) else { return nil }
        let p = base.advanced(by: y * CVPixelBufferGetBytesPerRow(pixelBuffer) + x * 4).assumingMemoryBound(to: UInt8.self)
        return (p[2], p[1], p[0])
    }
}

/// One VideoToolbox session for the whole canvas (ADR-0006). Not thread-safe: call `decode` from a
/// single thread (moonlight's decode thread, or the synthetic source's). `onFrame` runs on that thread.
final class VideoDecoder {
    var onFrame: ((DecodedFrame) -> Void)?

    private var format: CMVideoFormatDescription?
    private var session: VTDecompressionSession?
    private let textureCache: CVMetalTextureCache

    init?(device: MTLDevice) {
        var cache: CVMetalTextureCache?
        guard CVMetalTextureCacheCreate(nil, nil, device, nil, &cache) == kCVReturnSuccess, let cache else { return nil }
        textureCache = cache
    }

    /// Decodes synchronously. Returns false when the decoder needs an IDR frame (moonlight's DR_NEED_IDR).
    func decode(_ frame: VideoFrame) -> Bool {
        if !frame.parameterSets.isEmpty, !updateFormat(frame) { return false }
        guard let session, let format else { return false }

        let data = AnnexB.lengthPrefixed(frame.annexB)
        var block: CMBlockBuffer?
        guard CMBlockBufferCreateWithMemoryBlock(
            allocator: nil, memoryBlock: nil, blockLength: data.count, blockAllocator: nil,
            customBlockSource: nil, offsetToData: 0, dataLength: data.count,
            flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block
        ) == noErr, let block else { return false }
        let copied = data.withUnsafeBytes {
            CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: block, offsetIntoDestination: 0, dataLength: data.count)
        }
        var sample: CMSampleBuffer?
        var size = data.count
        guard copied == noErr, CMSampleBufferCreateReady(
            allocator: nil, dataBuffer: block, formatDescription: format, sampleCount: 1,
            sampleTimingEntryCount: 0, sampleTimingArray: nil, sampleSizeEntryCount: 1,
            sampleSizeArray: &size, sampleBufferOut: &sample
        ) == noErr, let sample else { return false }

        let status = VTDecompressionSessionDecodeFrame(session, sampleBuffer: sample, flags: [], infoFlagsOut: nil) {
            [weak self] status, _, image, _, _ in
            guard status == noErr, let image else { return }
            self?.deliver(image)
        }
        if status == kVTInvalidSessionErr { self.session = nil } // e.g. after sleep; the next IDR rebuilds it
        return status == noErr
    }

    /// New parameter sets: keep the session if it can take them, else make a new one.
    private func updateFormat(_ frame: VideoFrame) -> Bool {
        let sets = frame.parameterSets
        let copies = sets.map { d -> UnsafeMutablePointer<UInt8> in
            let p = UnsafeMutablePointer<UInt8>.allocate(capacity: d.count)
            d.copyBytes(to: p, count: d.count)
            return p
        }
        defer { copies.forEach { $0.deallocate() } }
        let pointers = copies.map { UnsafePointer($0) }
        let sizes = sets.map(\.count)
        var fmt: CMFormatDescription?
        let status: OSStatus
        switch frame.codec {
        case .h264:
            status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                allocator: nil, parameterSetCount: sets.count, parameterSetPointers: pointers,
                parameterSetSizes: sizes, nalUnitHeaderLength: 4, formatDescriptionOut: &fmt)
        case .hevc:
            status = CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                allocator: nil, parameterSetCount: sets.count, parameterSetPointers: pointers,
                parameterSetSizes: sizes, nalUnitHeaderLength: 4, extensions: nil, formatDescriptionOut: &fmt)
        }
        guard status == noErr, let fmt else {
            mosaicLog("video: bad parameter sets (\(status))")
            return false
        }
        if let session, VTDecompressionSessionCanAcceptFormatDescription(session, formatDescription: fmt) {
            format = fmt
            return true
        }
        if let session { VTDecompressionSessionInvalidate(session) }
        session = nil
        let output: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
            kCVPixelBufferMetalCompatibilityKey: true,
            kCVPixelBufferIOSurfacePropertiesKey: [CFString: Any](),
        ]
        let spec: [CFString: Any] = [kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder: true]
        var created: VTDecompressionSession?
        let made = VTDecompressionSessionCreate(
            allocator: nil, formatDescription: fmt, decoderSpecification: spec as CFDictionary,
            imageBufferAttributes: output as CFDictionary, outputCallback: nil, decompressionSessionOut: &created)
        guard made == noErr, let created else {
            mosaicLog("video: cannot create decoder (\(made))")
            return false
        }
        VTSessionSetProperty(created, key: kVTDecompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        let dims = CMVideoFormatDescriptionGetDimensions(fmt)
        mosaicLog("video: decoder \(frame.codec) \(dims.width)x\(dims.height)")
        session = created
        format = fmt
        return true
    }

    private func deliver(_ image: CVImageBuffer) {
        var cvTexture: CVMetalTexture?
        CVMetalTextureCacheCreateTextureFromImage(
            nil, textureCache, image, nil, .bgra8Unorm,
            CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image), 0, &cvTexture)
        guard let cvTexture, let texture = CVMetalTextureGetTexture(cvTexture) else { return }
        onFrame?(DecodedFrame(texture: texture, pixelBuffer: image, backing: cvTexture))
    }
}

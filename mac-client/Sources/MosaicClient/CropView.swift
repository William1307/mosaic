import AppKit
import Metal
import MosaicCore
import QuartzCore

/// Shared Metal state: one device, one queue, one pipeline, and the latest decoded canvas frame.
/// Main thread only.
@MainActor
final class CanvasRenderer {
    let device: MTLDevice
    let queue: MTLCommandQueue
    let pipeline: MTLRenderPipelineState
    /// Latest decoded frame of the whole canvas.
    var frame: DecodedFrame?
    /// Canvas size from the host's hello; the texture may be a scaled copy of it (synthetic video).
    var helloCanvas: Size?
    /// Size Apollo's virtual display was launched at. Wins over hello, which the agent measured
    /// before that display existed (and a reconnect mid-stream must not undo it).
    var streamCanvas: Size?
    var canvas: Size? { streamCanvas ?? helloCanvas }

    // Draws a quad covering the drawable, sampling rect (x, y, w, h in 0...1, origin top-left).
    private static let shader = """
    #include <metal_stdlib>
    using namespace metal;
    struct V { float4 pos [[position]]; float2 uv; };
    vertex V crop_vertex(uint vid [[vertex_id]], constant float4 &rect [[buffer(0)]]) {
        float2 p = float2(vid & 1, vid >> 1);
        V o;
        o.pos = float4(p.x * 2 - 1, 1 - p.y * 2, 0, 1);
        o.uv = rect.xy + p * rect.zw;
        return o;
    }
    fragment float4 crop_fragment(V in [[stage_in]], texture2d<float> canvas [[texture(0)]]) {
        constexpr sampler s(filter::linear, address::clamp_to_edge);
        return canvas.sample(s, in.uv);
    }
    """

    init?() {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue() else { return nil }
        do {
            let library = try device.makeLibrary(source: Self.shader, options: nil)
            let desc = MTLRenderPipelineDescriptor()
            desc.vertexFunction = library.makeFunction(name: "crop_vertex")
            desc.fragmentFunction = library.makeFunction(name: "crop_fragment")
            desc.colorAttachments[0].pixelFormat = .bgra8Unorm
            pipeline = try device.makeRenderPipelineState(descriptor: desc)
        } catch {
            mosaicLog("metal: \(error)")
            return nil
        }
        self.device = device
        self.queue = queue
    }
}

/// A remote window's content: its rectangle of the shared canvas texture (CanvasMapping.textureRect).
@MainActor
final class CropView: NSView {
    var remote: RemoteWindow {
        didSet { render() }
    }

    private let renderer: CanvasRenderer
    private let metalLayer = CAMetalLayer()

    init(window: RemoteWindow, renderer: CanvasRenderer) {
        remote = window
        self.renderer = renderer
        super.init(frame: .zero)
        metalLayer.device = renderer.device
        metalLayer.pixelFormat = .bgra8Unorm
        metalLayer.framebufferOnly = true
        metalLayer.backgroundColor = NSColor.black.cgColor
        wantsLayer = true
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("not used")
    }

    override func makeBackingLayer() -> CALayer { metalLayer }

    override func layout() {
        super.layout()
        updateDrawableSize()
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        updateDrawableSize()
    }

    private func updateDrawableSize() {
        let scale = window?.backingScaleFactor ?? 2
        metalLayer.contentsScale = scale
        let size = CGSize(width: bounds.width * scale, height: bounds.height * scale)
        guard size.width >= 1, size.height >= 1, size != metalLayer.drawableSize else { return }
        metalLayer.drawableSize = size
        render()
    }

    func render() {
        guard let frame = renderer.frame,
              metalLayer.drawableSize.width >= 1,
              let drawable = metalLayer.nextDrawable(),
              let commands = renderer.queue.makeCommandBuffer() else { return }
        let canvas = renderer.canvas ?? Size(width: frame.texture.width, height: frame.texture.height)
        let r = CanvasMapping.textureRect(of: remote, canvas: canvas)
        var rect = SIMD4<Float>(Float(r.x), Float(r.y), Float(r.width), Float(r.height))

        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .dontCare
        pass.colorAttachments[0].storeAction = .store
        guard let encoder = commands.makeRenderCommandEncoder(descriptor: pass) else { return }
        encoder.setRenderPipelineState(renderer.pipeline)
        encoder.setVertexBytes(&rect, length: MemoryLayout<SIMD4<Float>>.size, index: 0)
        encoder.setFragmentTexture(frame.texture, index: 0)
        encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4)
        encoder.endEncoding()
        commands.present(drawable)
        commands.addCompletedHandler { _ in _ = frame } // keep the pixel buffer until the GPU is done
        commands.commit()
    }
}

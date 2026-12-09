// swift-tools-version:5.10
// Swift 5 language mode on purpose: the AppKit/Network glue is main-thread-only and
// strict Swift 6 concurrency checking would add noise before the design settles.
import PackageDescription

let package = Package(
    name: "MosaicClient",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "MosaicClient", targets: ["MosaicClient"]),
        .library(name: "MosaicCore", targets: ["MosaicCore"]),
    ],
    targets: [
        // Pure Swift + Foundation. No AppKit, no Network: everything here is unit-tested.
        .target(name: "MosaicCore"),
        // The macOS app: AppKit windows + Network.framework connection.
        .executableTarget(name: "MosaicClient", dependencies: ["MosaicCore"]),
        .testTarget(name: "MosaicCoreTests", dependencies: ["MosaicCore"]),
    ]
)

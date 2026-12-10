// swift-tools-version:5.10
// Swift 5 language mode on purpose: the AppKit/Network glue is main-thread-only and
// strict Swift 6 concurrency checking would add noise before the design settles.
import Foundation
import PackageDescription

// Homebrew openssl@3 (ADR-0006), linked statically so the binary doesn't need Homebrew at runtime.
let openssl = ["/opt/homebrew/opt/openssl@3", "/usr/local/opt/openssl@3"]
    .first { FileManager.default.fileExists(atPath: $0) } ?? "/opt/homebrew/opt/openssl@3"

// moonlight-common-c is compiled from vendor/ through the CMoonlight/moonlight-common-c symlink;
// this mirrors its CMakeLists.txt (library sources, enet, the nanors files it uses).
let mlc = "moonlight-common-c"
let enetSources = ["callbacks", "compress", "host", "list", "packet", "peer", "protocol", "unix"]
    .map { "\(mlc)/enet/\($0).c" }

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
        // Moonlight streaming protocol (vendor/moonlight-common-c), C.
        .target(
            name: "CMoonlight",
            sources: ["\(mlc)/src"] + enetSources + [
                "\(mlc)/nanors/rs.c",
                "\(mlc)/nanors/deps/obl/oblas_common.c",
                "\(mlc)/nanors/deps/obl/oblas_lite.c",
            ],
            cSettings: [
                .headerSearchPath("\(mlc)/enet/include"),
                .headerSearchPath("\(mlc)/nanors"),
                .headerSearchPath("\(mlc)/nanors/deps"),
                .headerSearchPath("\(mlc)/nanors/deps/obl"),
                .define("HAS_SOCKLEN_T", to: "1"),
                .define("HAS_FCNTL", to: "1"),
                .define("HAS_IOCTL", to: "1"),
                .define("HAS_POLL", to: "1"),
                .define("HAS_GETADDRINFO", to: "1"),
                .define("HAS_GETNAMEINFO", to: "1"),
                .define("HAS_INET_PTON", to: "1"),
                .define("HAS_INET_NTOP", to: "1"),
                .define("HAS_MSGHDR_FLAGS", to: "1"),
                .define("__APPLE_USE_RFC_3542", to: "1"), // enet's IPv6 socket options on macOS
                .define("NDEBUG", .when(configuration: .release)),
                // Upstream's CMake doesn't warn on 64→32 narrowing; SwiftPM does, ~20 times in vendor code.
                .unsafeFlags(["-I\(openssl)/include", "-Wno-shorten-64-to-32"]),
            ],
            linkerSettings: [
                .linkedLibrary("expat"),
                .unsafeFlags(["\(openssl)/lib/libcrypto.a"]),
            ]
        ),
        // Client certificate + PKCS#12 for pairing, on the same OpenSSL (ADR-0006).
        .target(
            name: "CMosaicCrypto",
            cSettings: [.unsafeFlags(["-I\(openssl)/include"])],
            linkerSettings: [.unsafeFlags(["\(openssl)/lib/libcrypto.a"])]
        ),
        // Talking to Apollo: client identity, pairing, launch. No AppKit, tested.
        .target(name: "MosaicStream", dependencies: ["MosaicCore", "CMoonlight", "CMosaicCrypto"]),
        // The macOS app: AppKit windows + Network.framework connection.
        .executableTarget(name: "MosaicClient", dependencies: ["MosaicCore", "MosaicStream", "CMoonlight"]),
        .testTarget(name: "MosaicCoreTests", dependencies: ["MosaicCore"]),
        .testTarget(name: "MosaicStreamTests", dependencies: ["MosaicStream"]),
    ]
)

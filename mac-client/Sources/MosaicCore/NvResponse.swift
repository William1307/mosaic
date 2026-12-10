import Foundation

/// A GameStream/Apollo HTTP response: `<root status_code="200" status_message="..."> <name>value</name>... </root>`.
/// Errors come back as XML with HTTP 200, so the status to check is `statusCode`, not the HTTP one.
public struct NvResponse: Equatable {
    public var statusCode: Int
    public var statusMessage: String
    /// First value of each direct child of <root>.
    public var values: [String: String]
    /// Every direct child of <root> with the values of its own children, e.g. each <App> of /applist.
    public var items: [Item]

    public struct Item: Equatable {
        public var name: String
        public var values: [String: String]
    }

    public var isOK: Bool { statusCode == 200 }
    public subscript(name: String) -> String? { values[name] }

    public init?(xml: Data) {
        let reader = Reader()
        let parser = XMLParser(data: xml)
        parser.delegate = reader
        parser.shouldResolveExternalEntities = false
        guard parser.parse(), let code = reader.statusCode else { return nil }
        statusCode = code
        statusMessage = reader.statusMessage
        values = reader.values
        items = reader.items
    }

    private final class Reader: NSObject, XMLParserDelegate {
        var statusCode: Int?
        var statusMessage = ""
        var values: [String: String] = [:]
        var items: [Item] = []
        private var depth = 0
        private var element: String?
        private var text = ""

        func parser(_ parser: XMLParser, didStartElement name: String, namespaceURI: String?,
                    qualifiedName: String?, attributes: [String: String] = [:]) {
            depth += 1
            if depth == 1, name == "root" {
                statusCode = attributes["status_code"].flatMap { Int($0) }
                statusMessage = attributes["status_message"] ?? ""
            } else if depth == 2 {
                element = name
                text = ""
                items.append(Item(name: name, values: [:]))
            } else if depth == 3 {
                text = ""
            }
        }

        func parser(_ parser: XMLParser, foundCharacters string: String) {
            if depth == 2 || depth == 3 { text += string }
        }

        func parser(_ parser: XMLParser, didEndElement name: String, namespaceURI: String?, qualifiedName: String?) {
            let value = text.trimmingCharacters(in: .whitespacesAndNewlines)
            if depth == 2, let element, values[element] == nil {
                values[element] = value
            } else if depth == 3, !items.isEmpty, items[items.count - 1].values[name] == nil {
                items[items.count - 1].values[name] = value
                text = ""
            }
            depth -= 1
        }
    }
}

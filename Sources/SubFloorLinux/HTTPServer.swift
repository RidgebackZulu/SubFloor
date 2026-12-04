import Foundation
import Glibc
import Synchronization

/// A small HTTP/1.1 server on the loopback interface for SubFloor's web UI: static files, a JSON
/// command endpoint and a Server-Sent Events stream (spectrum frames and state). One thread per
/// connection; the browser keeps two or three open.
///
/// **Who may talk to it.** It listens on 127.0.0.1 only. A request whose Host is not a loopback name
/// is refused (DNS rebinding), and a POST must carry `X-SubFloor: 1`, a header no other site's page
/// can send here without a CORS preflight that this server never grants (cross-site requests).
final class HTTPServer: @unchecked Sendable {
    struct Request {
        var method: String
        var path: String
        var query: [String: String]
        var headers: [String: String]
        var body: Data
    }

    struct Response {
        var status: Int
        var contentType: String
        var body: Data
        var headers: [String: String] = [:]

        static func json(_ object: Any, status: Int = 200) -> Response {
            let data = (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])) ?? Data("{}".utf8)
            return Response(status: status, contentType: "application/json", body: data)
        }
        static func text(_ s: String, status: Int) -> Response {
            Response(status: status, contentType: "text/plain; charset=utf-8", body: Data(s.utf8))
        }
    }

    /// An open event stream. `send` returns false once the browser has gone.
    final class EventStream: @unchecked Sendable {
        fileprivate let fd: Int32
        private let lock = NSLock()
        private var open = true

        fileprivate init(fd: Int32) { self.fd = fd }

        var isOpen: Bool { lock.withLock { open } }

        @discardableResult
        func send(event: String, data: String) -> Bool {
            var message = "event: \(event)\n"
            for line in data.split(separator: "\n", omittingEmptySubsequences: false) { message += "data: \(line)\n" }
            message += "\n"
            return write(Data(message.utf8))
        }

        fileprivate func write(_ data: Data) -> Bool {
            lock.lock()
            defer { lock.unlock() }
            guard open else { return false }
            if !HTTPServer.writeAll(fd, data) {
                open = false
                shutdown(fd, Int32(SHUT_RDWR))
                return false
            }
            return true
        }

        /// Ends the stream; the connection's thread closes the socket.
        func close() {
            lock.withLock {
                if open { open = false; shutdown(fd, Int32(SHUT_RDWR)) }
            }
        }
    }

    let port: UInt16
    private var listener: Int32 = -1
    private let handler: @Sendable (Request) -> Response
    private let onStream: @Sendable (EventStream) -> Void

    /// `handler` answers ordinary requests; `GET /api/events` becomes an `EventStream` handed to `onStream`.
    init(port: UInt16, handler: @escaping @Sendable (Request) -> Response, onStream: @escaping @Sendable (EventStream) -> Void) {
        self.port = port
        self.handler = handler
        self.onStream = onStream
    }

    /// Binds and starts accepting on a background thread. Throws when the port is taken.
    func start() throws {
        let fd = socket(AF_INET, Int32(SOCK_STREAM.rawValue), 0)
        guard fd >= 0 else { throw ServerError("socket() failed: \(String(cString: strerror(errno)))") }
        var yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))
        var addr = sockaddr_in()
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = port.bigEndian
        addr.sin_addr.s_addr = inet_addr("127.0.0.1")
        let bound = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        guard bound == 0, listen(fd, 16) == 0 else {
            let why = String(cString: strerror(errno))
            Glibc.close(fd)
            throw ServerError("Cannot listen on 127.0.0.1:\(port): \(why)")
        }
        listener = fd
        let t = Thread { [unowned self] in acceptLoop() }
        t.name = "SubFloor HTTP"
        t.start()
    }

    struct ServerError: Error, CustomStringConvertible {
        let description: String
        init(_ d: String) { description = d }
    }

    private func acceptLoop() {
        while true {
            let client = accept(listener, nil, nil)
            if client < 0 {
                if errno == EINTR { continue }
                return
            }
            var one: Int32 = 1
            setsockopt(client, Int32(IPPROTO_TCP), TCP_NODELAY, &one, socklen_t(MemoryLayout<Int32>.size))
            let t = Thread { [unowned self] in serve(client) }
            t.name = "SubFloor HTTP client"
            t.start()
        }
    }

    // MARK: Connection

    private func serve(_ fd: Int32) {
        defer { Glibc.close(fd) }
        var buffer = Data()
        while true {
            guard let request = readRequest(fd, &buffer) else { return }
            guard Self.isLoopbackHost(request.headers["host"]) else {
                _ = Self.writeAll(fd, Self.encode(.text("Forbidden host", status: 403), keepAlive: false))
                return
            }
            if request.method == "GET", request.path == "/api/events" {
                let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: keep-alive\r\nX-Accel-Buffering: no\r\n\r\n"
                guard Self.writeAll(fd, Data(head.utf8)) else { return }
                let stream = EventStream(fd: fd)
                onStream(stream)
                // The connection stays with the stream until the browser closes it, or a write fails
                // (which shuts the socket down, so this read returns).
                var byte: UInt8 = 0
                while recv(fd, &byte, 1, 0) > 0 {}
                stream.close()
                return
            }
            var response: Response
            if request.method == "POST", request.headers["x-subfloor"] != "1" {
                response = .text("Missing X-SubFloor header", status: 403)
            } else {
                response = handler(request)
            }
            let keepAlive = request.headers["connection"]?.lowercased() != "close"
            response.headers["Cache-Control"] = response.headers["Cache-Control"] ?? "no-store"
            guard Self.writeAll(fd, Self.encode(response, keepAlive: keepAlive)), keepAlive else { return }
        }
    }

    static func isLoopbackHost(_ host: String?) -> Bool {
        guard let host else { return false }
        let name: Substring
        if host.hasPrefix("[") {
            name = host.dropFirst().prefix { $0 != "]" }
        } else {
            name = host.split(separator: ":", maxSplits: 1).first ?? ""
        }
        return ["127.0.0.1", "localhost", "::1"].contains(name.lowercased())
    }

    /// Reads one request (headers and a Content-Length body); nil when the connection ends.
    private func readRequest(_ fd: Int32, _ buffer: inout Data) -> Request? {
        let separator = Data("\r\n\r\n".utf8)
        var chunk = [UInt8](repeating: 0, count: 16_384)
        while buffer.range(of: separator) == nil {
            guard buffer.count < 64 * 1024 else { return nil }
            let n = recv(fd, &chunk, chunk.count, 0)
            guard n > 0 else { return nil }
            buffer.append(contentsOf: chunk[0..<n])
        }
        let headEnd = buffer.range(of: separator)!
        let head = String(decoding: buffer[buffer.startIndex..<headEnd.lowerBound], as: UTF8.self)
        buffer.removeSubrange(buffer.startIndex..<headEnd.upperBound)
        var lines = head.components(separatedBy: "\r\n")
        let requestLine = lines.removeFirst().split(separator: " ")
        guard requestLine.count >= 2 else { return nil }
        var headers: [String: String] = [:]
        for line in lines {
            guard let colon = line.firstIndex(of: ":") else { continue }
            headers[line[..<colon].lowercased()] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
        }
        let length = Int(headers["content-length"] ?? "0") ?? 0
        guard length <= 1 << 20 else { return nil }
        while buffer.count < length {
            let n = recv(fd, &chunk, chunk.count, 0)
            guard n > 0 else { return nil }
            buffer.append(contentsOf: chunk[0..<n])
        }
        let body = buffer.prefix(length)
        buffer.removeFirst(length)
        let target = String(requestLine[1])
        let parts = target.split(separator: "?", maxSplits: 1)
        var query: [String: String] = [:]
        if parts.count == 2 {
            for pair in parts[1].split(separator: "&") {
                let kv = pair.split(separator: "=", maxSplits: 1).map { String($0).removingPercentEncoding ?? String($0) }
                if kv.count == 2 { query[kv[0]] = kv[1] }
            }
        }
        return Request(method: String(requestLine[0]), path: String(parts.first ?? "/"), query: query, headers: headers, body: Data(body))
    }

    private static func encode(_ r: Response, keepAlive: Bool) -> Data {
        let reason = [200: "OK", 204: "No Content", 400: "Bad Request", 403: "Forbidden", 404: "Not Found", 405: "Method Not Allowed", 500: "Internal Server Error"][r.status] ?? "Status"
        var head = "HTTP/1.1 \(r.status) \(reason)\r\nContent-Type: \(r.contentType)\r\nContent-Length: \(r.body.count)\r\n"
        head += "X-Content-Type-Options: nosniff\r\nConnection: \(keepAlive ? "keep-alive" : "close")\r\n"
        for (k, v) in r.headers.sorted(by: { $0.key < $1.key }) { head += "\(k): \(v)\r\n" }
        head += "\r\n"
        var out = Data(head.utf8)
        out.append(r.body)
        return out
    }

    fileprivate static func writeAll(_ fd: Int32, _ data: Data) -> Bool {
        data.withUnsafeBytes { raw in
            guard var p = raw.baseAddress else { return true }
            var left = raw.count
            while left > 0 {
                let n = send(fd, p, left, Int32(MSG_NOSIGNAL))
                if n < 0 {
                    if errno == EINTR { continue }
                    return false
                }
                p += n
                left -= n
            }
            return true
        }
    }
}

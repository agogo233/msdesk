// @author kongweiguang

import Foundation

// MARK: - 远程协助分享口令纯 Swift 预解析器

/// 协助口令与 6 位 PIN 本地智能拆填器（既可在无 FFI 依赖下独立单测，也可作为 Rust `parse_assist_input` 的前置轻量校验）。
public enum AssistTicketParser {
    /// 从整段分享口令（如微信复制的 `【nnDesk 远程协助】连接票据：nnd1:xxxx 验证码：847 291`）中拆出票据/节点 ID 与 6 位数字验证码。
    public static func parse(_ rawText: String) -> ParsedAssistTicket {
        let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return ParsedAssistTicket(valid: false, errorMessage: nil)
        }

        // 1. 提取 `nnd1:` 分享票据 token
        let tokens = trimmed.components(separatedBy: .whitespacesAndNewlines)
        var extractedTicket: String?
        for token in tokens {
            let cleaned = token.trimmingCharacters(in: CharacterSet(charactersIn: "，。；！？、【】()[]<>\"'"))
            if let range = cleaned.range(of: "nnd1:", options: [.caseInsensitive]) {
                let candidate = String(cleaned[range.lowerBound...])
                if candidate.count > 8 {
                    extractedTicket = candidate
                    break
                }
            }
        }

        // 2. 提取 6 位 PIN（兼容 `847 291`、`847-291` 或连续 6 位 `847291`）
        let extractedPin = extractSixDigitPin(from: trimmed, ticketSubstring: extractedTicket)

        if let ticket = extractedTicket {
            return ParsedAssistTicket(
                valid: true,
                normalizedTicket: ticket,
                endpointId: nil,
                extractedPin: extractedPin
            )
        }

        // 3. 若不含 `nnd1:`，检查是否为 52~68 位十六进制 / Base32 Iroh `EndpointId`
        for token in tokens {
            let cleaned = token.trimmingCharacters(in: CharacterSet(charactersIn: "，。；！？、【】()[]<>\"'"))
            if isLikelyEndpointId(cleaned) {
                return ParsedAssistTicket(
                    valid: true,
                    normalizedTicket: cleaned,
                    endpointId: cleaned,
                    extractedPin: extractedPin
                )
            }
        }

        return ParsedAssistTicket(
            valid: false,
            extractedPin: extractedPin,
            errorMessage: "未识别到有效的 nnd1: 连接票据或电脑节点 ID"
        )
    }

    /// 将 6 位数字验证码格式化为易读的 `3+3` 分组展示（如 `"847291" -> "847 291"`），非纯数字密码原样保留。
    public static func formatPinDisplay(_ raw: String) -> String {
        let compact = raw.filter { !$0.isWhitespace && $0 != "-" }
        guard compact.count == 6, compact.allSatisfy(\.isNumber) else {
            return raw
        }
        let prefix = compact.prefix(3)
        let suffix = compact.suffix(3)
        return "\(prefix) \(suffix)"
    }

    private static func isLikelyEndpointId(_ text: String) -> Bool {
        guard (32...72).contains(text.count) else { return false }
        return text.allSatisfy { ch in
            ch.isASCII && (ch.isLetter || ch.isNumber || ch == "-" || ch == "_")
        }
    }

    private static func extractSixDigitPin(from fullText: String, ticketSubstring: String?) -> String? {
        var scrubbed = fullText
        if let ticketSubstring {
            scrubbed = scrubbed.replacingOccurrences(of: ticketSubstring, with: " ")
        }

        // 优先匹配 `123 456` 或 `123-456` 分组数字
        let groupedPattern = #"(?<![0-9])([0-9]{3})[\s\-]([0-9]{3})(?![0-9])"#
        if let regex = try? NSRegularExpression(pattern: groupedPattern),
           let match = regex.firstMatch(in: scrubbed, range: NSRange(scrubbed.startIndex..., in: scrubbed)),
           let r1 = Range(match.range(at: 1), in: scrubbed),
           let r2 = Range(match.range(at: 2), in: scrubbed)
        {
            return String(scrubbed[r1]) + String(scrubbed[r2])
        }

        // 匹配独立 6 位数字
        let plainPattern = #"(?<![0-9A-Za-z])([0-9]{6})(?![0-9A-Za-z])"#
        if let regex = try? NSRegularExpression(pattern: plainPattern),
           let match = regex.firstMatch(in: scrubbed, range: NSRange(scrubbed.startIndex..., in: scrubbed)),
           let r1 = Range(match.range(at: 1), in: scrubbed)
        {
            return String(scrubbed[r1])
        }
        return nil
    }
}

// MARK: - 本地 TCP 端口映射 7 预设模板与冲突顺延校验器

/// 常用远端开发/运维服务一键端口映射模板（1:1 对齐 `design-mobile.md` §5.3）。
public struct PortForwardPreset: Identifiable, Equatable, Hashable, Sendable {
    public static let defaultLoopbackHost = "127.0.0.1"

    public let id: String
    public let title: String
    public let remoteHost: String
    public let remotePort: Int
    public let suggestedLocalPort: Int
    public let isWebService: Bool

    public init(
        id: String,
        title: String,
        remoteHost: String = Self.defaultLoopbackHost,
        remotePort: Int,
        suggestedLocalPort: Int,
        isWebService: Bool
    ) {
        self.id = id
        self.title = title
        self.remoteHost = remoteHost
        self.remotePort = remotePort
        self.suggestedLocalPort = suggestedLocalPort
        self.isWebService = isWebService
    }

    /// 根据远端端口推导 iOS 用户态非特权默认本地端口（`< 1024` 如 `22 -> 10022`，`80 -> 10080`）。
    public static func defaultSuggestedLocalPort(for remotePort: Int) -> Int {
        if remotePort < PortForwardValidator.minUnprivilegedLocalPort {
            return 10_000 + max(remotePort, 1)
        }
        return min(remotePort, PortForwardValidator.maxTcpPort)
    }

    /// 内置 7 个高频一键填表预设胶囊。
    public static let allPresets: [PortForwardPreset] = [
        PortForwardPreset(id: "web_5173", title: "Web 5173", remotePort: 5173, suggestedLocalPort: 5173, isWebService: true),
        PortForwardPreset(id: "web_8080", title: "Web 8080", remotePort: 8080, suggestedLocalPort: 8080, isWebService: true),
        PortForwardPreset(id: "web_3000", title: "Web 3000", remotePort: 3000, suggestedLocalPort: 3000, isWebService: true),
        PortForwardPreset(id: "ssh_22", title: "SSH 22", remotePort: 22, suggestedLocalPort: 10022, isWebService: false),
        PortForwardPreset(id: "rdp_3389", title: "RDP 3389", remotePort: 3389, suggestedLocalPort: 3389, isWebService: false),
        PortForwardPreset(id: "mysql_3306", title: "MySQL 3306", remotePort: 3306, suggestedLocalPort: 3306, isWebService: false),
        PortForwardPreset(id: "redis_6379", title: "Redis 6379", remotePort: 6379, suggestedLocalPort: 6379, isWebService: false),
    ]
}

/// 端口映射规则表单实时校验结果。
public struct PortForwardFormValidation: Equatable, Sendable {
    public let isValid: Bool
    public let normalizedName: String
    public let normalizedRemoteHost: String
    public let remotePort: Int
    public let localPort: Int
    public let remoteHostError: String?
    public let remotePortError: String?
    public let localPortError: String?
    public let suggestedLocalPort: Int?

    public init(
        isValid: Bool = false,
        normalizedName: String = "",
        normalizedRemoteHost: String = PortForwardPreset.defaultLoopbackHost,
        remotePort: Int = 0,
        localPort: Int = 0,
        remoteHostError: String? = nil,
        remotePortError: String? = nil,
        localPortError: String? = nil,
        suggestedLocalPort: Int? = nil
    ) {
        self.isValid = isValid
        self.normalizedName = normalizedName
        self.normalizedRemoteHost = normalizedRemoteHost
        self.remotePort = remotePort
        self.localPort = localPort
        self.remoteHostError = remoteHostError
        self.remotePortError = remotePortError
        self.localPortError = localPortError
        self.suggestedLocalPort = suggestedLocalPort
    }
}

/// 端口输入清洗与 `1024..65535` 冲突顺延校验器。
public enum PortForwardValidator {
    public static let minTcpPort: Int = 1
    public static let minUnprivilegedLocalPort: Int = 1024
    public static let maxTcpPort: Int = 65535

    /// 过滤端口文本输入，仅保留最多 5 位 ASCII 数字。
    public static func sanitizePortDigits(_ raw: String) -> String {
        String(raw.filter { $0.isASCII && $0.isNumber }.prefix(5))
    }

    /// 校验端口映射表单草稿并在特权端口（`<1024`）或本地监听占用时计算顺延空闲端口建议。
    public static func validate(
        nameDraft: String,
        remoteHostDraft: String,
        remotePortDraft: String,
        localPortDraft: String,
        existingTunnels: [PortForwardTunnelItem],
        portCheckProvider: ((Int) -> LocalPortCheckResult?)? = nil
    ) -> PortForwardFormValidation {
        let trimmedHost = remoteHostDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanHost = trimmedHost.isEmpty ? PortForwardPreset.defaultLoopbackHost : trimmedHost
        let hostValid = cleanHost.count <= 253 && cleanHost.allSatisfy { ch in
            ch.isASCII && (ch.isLetter || ch.isNumber || ch == "." || ch == "-" || ch == "_" || ch == ":")
        }
        let hostErr: String? = hostValid ? nil : "请输入合法的远端 IP 或主机名（如 127.0.0.1）"

        let cleanRemotePortText = remotePortDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let remotePort = Int(cleanRemotePortText)
        let remotePortErr: String? = if cleanRemotePortText.isEmpty {
            "请填写远端目标端口"
        } else if let remotePort, (minTcpPort...maxTcpPort).contains(remotePort) {
            nil
        } else {
            "远端端口须在 \(minTcpPort)..\(maxTcpPort) 之间"
        }

        let cleanLocalPortText = localPortDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let localPort = Int(cleanLocalPortText)
        var suggestedPort: Int?
        let localPortErr: String?

        if cleanLocalPortText.isEmpty {
            localPortErr = "请填写本机监听端口"
        } else if localPort == nil || !(minTcpPort...maxTcpPort).contains(localPort!) {
            suggestedPort = PortForwardPreset.defaultSuggestedLocalPort(for: remotePort ?? 8080)
            localPortErr = "本地端口须在 \(minUnprivilegedLocalPort)..\(maxTcpPort) 之间"
        } else if let lp = localPort, lp < minUnprivilegedLocalPort {
            let check = portCheckProvider?(lp)
            let fallback = nextAvailablePort(
                startingAt: PortForwardPreset.defaultSuggestedLocalPort(for: lp),
                existingTunnels: existingTunnels
            )
            let suggestion = check?.suggestedPort ?? fallback
            suggestedPort = suggestion
            localPortErr = check?.reason ?? "iOS 限制绑定 1024 以下特权端口，建议改用 \(suggestion)"
        } else if let lp = localPort {
            if let conflict = existingTunnels.first(where: { $0.enabled && $0.localPort == lp }) {
                let suggestion = portCheckProvider?(lp)?.suggestedPort
                    ?? nextAvailablePort(startingAt: lp + 1, existingTunnels: existingTunnels)
                suggestedPort = suggestion
                localPortErr = "本地端口 \(lp) 已被「\(conflict.name)」占用，建议改用 \(suggestion)"
            } else if let check = portCheckProvider?(lp), !check.available {
                suggestedPort = check.suggestedPort
                localPortErr = check.reason ?? "本地端口 \(lp) 已被系统占用，建议改用 \(check.suggestedPort)"
            } else {
                localPortErr = nil
            }
        } else {
            localPortErr = nil
        }

        let isValid = hostErr == nil && remotePortErr == nil && localPortErr == nil
            && remotePort != nil && localPort != nil
        let trimmedName = String(nameDraft.trimmingCharacters(in: .whitespacesAndNewlines).prefix(40))
        let resolvedName = if !trimmedName.isEmpty {
            trimmedName
        } else if let rp = remotePort {
            "转发 \(cleanHost):\(rp)"
        } else {
            ""
        }

        return PortForwardFormValidation(
            isValid: isValid,
            normalizedName: resolvedName,
            normalizedRemoteHost: cleanHost,
            remotePort: remotePort ?? 0,
            localPort: localPort ?? 0,
            remoteHostError: hostErr,
            remotePortError: remotePortErr,
            localPortError: localPortErr,
            suggestedLocalPort: suggestedPort
        )
    }

    /// 格式化单条隧道的活跃连接与累计上下行流量摘要。
    public static func formatTelemetrySummary(_ tunnel: PortForwardTunnelItem) -> String {
        let base = "活跃 \(tunnel.activeConnections) · 累计 \(tunnel.totalConnections) 连"
        guard tunnel.bytesTx > 0 || tunnel.bytesRx > 0 else { return base }
        return "\(base) · ↑\(ByteSizeFormatter.format(tunnel.bytesTx)) ↓\(ByteSizeFormatter.format(tunnel.bytesRx))"
    }

    private static func nextAvailablePort(startingAt start: Int, existingTunnels: [PortForwardTunnelItem]) -> Int {
        let occupied = Set(existingTunnels.filter(\.enabled).map(\.localPort))
        var candidate = min(max(start, minUnprivilegedLocalPort), maxTcpPort)
        while candidate <= maxTcpPort && occupied.contains(candidate) {
            candidate += 1
        }
        return candidate <= maxTcpPort ? candidate : 18080
    }
}

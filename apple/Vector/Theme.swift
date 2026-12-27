import SwiftUI

enum Theme {
    static let canvas = Color(red: 0x14 / 255, green: 0x18 / 255, blue: 0x16 / 255)
    static let elevated = Color(red: 0x1D / 255, green: 0x20 / 255, blue: 0x1E / 255)
    static let hairline = Color(red: 0x2A / 255, green: 0x2F / 255, blue: 0x2C / 255)
    static let text = Color(red: 0xF3 / 255, green: 0xF4 / 255, blue: 0xF6 / 255)
    static let text2 = Color(red: 0xA7 / 255, green: 0xAD / 255, blue: 0xA8 / 255)
    static let muted = Color(red: 0x8B / 255, green: 0x92 / 255, blue: 0x8C / 255)
    static let accent = Color(red: 0xC8 / 255, green: 0xF0 / 255, blue: 0x4B / 255)
    static let accentText = Color(red: 0xC8 / 255, green: 0xF0 / 255, blue: 0x4B / 255)
    static let onAccent = Color(red: 0x0E / 255, green: 0x11 / 255, blue: 0x10 / 255)
    static let danger = Color(red: 0xFF / 255, green: 0x7A / 255, blue: 0x66 / 255)
    static let amber = Color(red: 0xE8 / 255, green: 0xB0 / 255, blue: 0x4A / 255)
    static let teal = Color(red: 0x4F / 255, green: 0xC3 / 255, blue: 0xB5 / 255)

    static func displayFont(size: CGFloat) -> Font {
        .custom("SpaceGrotesk-Medium", size: size, relativeTo: .title2)
    }

    static func bodyFont(size: CGFloat = 16, weight: Font.Weight = .regular) -> Font {
        let name = weight == .medium || weight == .semibold || weight == .bold ? "Inter-Medium" : "Inter-Regular"
        return .custom(name, size: size, relativeTo: .body)
    }
}

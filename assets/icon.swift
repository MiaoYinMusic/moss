// Draws the icon of Moss. Run: mkdir Moss.iconset && swift assets/icon.swift Moss.iconset && iconutil -c icns Moss.iconset -o assets/Moss.icns
import AppKit

func draw(_ px: Int) -> Data {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
        samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let c = NSGraphicsContext.current!.cgContext
    let s = CGFloat(px) / 1024
    c.scaleBy(x: s, y: s)
    func rgb(_ hex: Int, _ a: CGFloat = 1) -> CGColor {
        CGColor(srgbRed: CGFloat(hex >> 16 & 255) / 255, green: CGFloat(hex >> 8 & 255) / 255, blue: CGFloat(hex & 255) / 255, alpha: a)
    }
    let box = CGRect(x: 100, y: 100, width: 824, height: 824)
    let shape = CGPath(roundedRect: box, cornerWidth: 186, cornerHeight: 186, transform: nil)
    c.saveGState()
    c.setShadow(offset: CGSize(width: 0, height: -10 * s), blur: 24 * s, color: rgb(0x000000, 0.35))
    c.addPath(shape); c.setFillColor(rgb(0x16241C)); c.fillPath()
    c.restoreGState()
    c.saveGState()
    c.addPath(shape); c.clip()
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    c.drawLinearGradient(CGGradient(colorsSpace: space, colors: [rgb(0x24392D), rgb(0x0F1A14)] as CFArray, locations: [0, 1])!,
        start: CGPoint(x: 512, y: 924), end: CGPoint(x: 512, y: 100), options: [])
    // The blades: bars on a hill, higher in the middle, with the rhythm of a waveform.
    let heights: [CGFloat] = [0.20, 0.34, 0.52, 0.40, 0.72, 0.95, 0.66, 1.0, 0.78, 0.55, 0.84, 0.48, 0.60, 0.33, 0.22]
    let width: CGFloat = 30, gap: CGFloat = 14
    let total = CGFloat(heights.count) * width + CGFloat(heights.count - 1) * gap
    let left = 512 - total / 2, middle: CGFloat = 448
    let blades = CGMutablePath()
    for (i, h) in heights.enumerated() {
        let x = left + CGFloat(i) * (width + gap)
        let up = 60 + h * 220, down = 40 + h * 130
        blades.addRoundedRect(in: CGRect(x: x, y: middle - down, width: width, height: up + down), cornerWidth: width / 2, cornerHeight: width / 2)
    }
    c.addPath(blades); c.clip()
    c.drawLinearGradient(CGGradient(colorsSpace: space, colors: [rgb(0xD6F29B), rgb(0x8BCB5C), rgb(0x3E7D45)] as CFArray, locations: [0, 0.45, 1])!,
        start: CGPoint(x: 512, y: 736), end: CGPoint(x: 512, y: 266), options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    c.restoreGState()
    c.addPath(CGPath(roundedRect: box.insetBy(dx: 2, dy: 2), cornerWidth: 184, cornerHeight: 184, transform: nil))
    c.setStrokeColor(rgb(0xFFFFFF, 0.10)); c.setLineWidth(4); c.strokePath()
    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}
let folder = CommandLine.arguments[1]
for (name, px) in [("16x16", 16), ("16x16@2x", 32), ("32x32", 32), ("32x32@2x", 64), ("128x128", 128), ("128x128@2x", 256), ("256x256", 256), ("256x256@2x", 512), ("512x512", 512), ("512x512@2x", 1024)] {
    try! draw(px).write(to: URL(fileURLWithPath: "\(folder)/icon_\(name).png"))
}

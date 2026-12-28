// Local interoperability check. The generated PDFs are disposable.
import AppKit
import PDFKit

let directory = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let image = NSImage(size: NSSize(width: 600, height: 140))
image.lockFocus()
NSColor.white.setFill()
NSRect(x: 0, y: 0, width: 600, height: 140).fill()
("Hello reader" as NSString).draw(at: NSPoint(x: 50, y: 45),
    withAttributes: [.font: NSFont.systemFont(ofSize: 54), .foregroundColor: NSColor.black])
image.unlockFocus()
let document = PDFDocument()
let page = PDFPage(image: image)!
document.insert(page, at: 0)
let note = PDFAnnotation(bounds: CGRect(x: 10, y: 10, width: 20, height: 20),
    forType: .text, withProperties: nil)
note.contents = "From PDFKit"
page.addAnnotation(note)
guard document.write(to: directory.appendingPathComponent("scan.pdf")),
      document.write(to: directory.appendingPathComponent("protected.pdf"),
                     withOptions: [.userPasswordOption: "sample", .ownerPasswordOption: "owner"])
else { exit(1) }

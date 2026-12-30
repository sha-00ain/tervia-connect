import SwiftUI
import WebKit

@main
struct TerviaApp: App {
    var body: some Scene { WindowGroup { ContentView() } }
}

struct ContentView: View {
    @AppStorage("link") private var link = ""
    @State private var open: URL?

    var body: some View {
        if let url = open {
            VStack(spacing: 0) {
                Button("Close") { open = nil }.padding(6)
                Viewer(url: url)
            }
        } else {
            VStack(spacing: 16) {
                Text("Tervia Connect").font(.title.bold())
                TextField("Link shown on the other device", text: $link)
                    .textFieldStyle(.roundedBorder).keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                Button("Connect") {
                    if let url = URL(string: link), url.scheme == "https" { open = url }
                }.buttonStyle(.borderedProminent)
                Text("Developed by Aethryon Labs\nDeveloper: Md. Shakil Hossain").font(.footnote).multilineTextAlignment(.center)
            }.padding(24)
        }
    }
}

/// The same viewer page as in the browser, with its Welcome, About and Support screens.
struct Viewer: UIViewRepresentable {
    let url: URL
    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.allowsInlineMediaPlayback = true
        configuration.mediaTypesRequiringUserActionForPlayback = []
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.load(URLRequest(url: url))
        return view
    }
    func updateUIView(_ view: WKWebView, context: Context) {}
}

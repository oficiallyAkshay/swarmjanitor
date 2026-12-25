import AppKit
import SwiftUI
import SwarmJanitorCore

// The menu bar window: a small popover with the state Swarm Janitor's API gives, read again every few seconds while it
// is open. A front end only: the one read is GET /v1/state on api.sock.

@MainActor
final class Model: ObservableObject {
    @Published var reading: Dashboard.Reading?
    private let get: ApiTransport

    init(get: @escaping ApiTransport) { self.get = get }

    func refresh() {
        let get = self.get
        Task.detached {
            let reading = Dashboard.read(get)
            await MainActor.run { self.reading = reading }
        }
    }
}

struct DashboardView: View {
    @ObservedObject var model: Model
    @ObservedObject var groups: GroupsModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(model.reading.map(Dashboard.headline) ?? "Reading Swarm Janitor…").font(.headline)
            ForEach(model.reading.map(Dashboard.lines) ?? [], id: \.self) { Text($0).font(.callout).foregroundStyle(.secondary) }
            Divider()
            ItemGroupsView(model: groups)
            Divider()
            Button("Quit Swarm Janitor") { NSApp.terminate(nil) }.buttonStyle(.link)
        }
        .padding(14)
        .frame(width: 320, alignment: .leading)
        .accessibilityElement(children: .contain)
        .onAppear { model.refresh(); groups.refresh() }
    }
}

@MainActor
final class MenuBar: NSObject, NSPopoverDelegate {
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
    private let popover = NSPopover()
    private let model: Model
    private let groups: GroupsModel
    private var timer: Timer?

    init(get: @escaping ApiTransport) {
        model = Model(get: get)
        groups = GroupsModel(get: get)
        super.init()
        popover.behavior = .transient
        popover.delegate = self
        popover.contentViewController = NSHostingController(rootView: DashboardView(model: model, groups: groups))
        if let button = item.button {
            button.image = NSImage(systemSymbolName: "wind", accessibilityDescription: "Swarm Janitor")
            button.target = self
            button.action = #selector(toggle)
        }
    }

    @objc private func toggle() {
        guard let button = item.button else { return }
        if popover.isShown { popover.performClose(nil); return }
        model.refresh()
        groups.refresh()
        popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
        timer = Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [model, groups] _ in Task { @MainActor in model.refresh(); groups.refresh() } }
    }

    func popoverDidClose(_ notification: Notification) {
        timer?.invalidate()
        timer = nil
    }
}

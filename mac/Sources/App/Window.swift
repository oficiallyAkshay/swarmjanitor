import AppKit
import SwiftUI
import SwarmJanitorCore

// The menu bar window: a small popover with the state Swarm Janitor's API gives, read again every few seconds while it
// is open. A front end only: the one read is GET /v1/state on api.sock.

@MainActor
final class Model: ObservableObject {
    @Published var reading: Dashboard.Reading?
    @Published var card: ScorecardView.Reading?
    @Published var window = "1d"
    private let get: ApiTransport

    init(get: @escaping ApiTransport) { self.get = get }

    func refresh() {
        let get = self.get
        Task.detached {
            let reading = Dashboard.read(get)
            let card = ScorecardView.read(get)
            await MainActor.run { self.reading = reading; self.card = card }
        }
    }
}

struct DashboardView: View {
    @ObservedObject var model: Model
    @ObservedObject var groups: GroupsModel
    @ObservedObject var space: SpaceModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(model.reading.map(Dashboard.headline) ?? "Reading Swarm Janitor…").font(.headline)
            ForEach(model.reading.map(Dashboard.lines) ?? [], id: \.self) { Text($0).font(.callout).foregroundStyle(.secondary) }
            Divider()
            ItemGroupsView(model: groups)
            Divider()
            SpaceSection(model: space)
            Divider()
            ScorecardSection(card: model.card, window: $model.window)
            Divider()
            Button("Open the dashboard") { DashboardWindow.shared.show() }.buttonStyle(.link)
            Button("Quit Swarm Janitor") { NSApp.terminate(nil) }.buttonStyle(.link)
        }
        .padding(14)
        .frame(width: 320, alignment: .leading)
        .accessibilityElement(children: .contain)
        .onAppear { model.refresh(); groups.refresh(); space.refresh() }
    }
}

struct ScorecardSection: View {
    let card: ScorecardView.Reading?
    @Binding var window: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Scorecard").font(.headline)
            switch card {
            case .none: Text("Reading the scorecard…").font(.callout).foregroundStyle(.secondary)
            case .some(.engineOff): Text("No scorecard: Swarm Janitor is not running").font(.callout).foregroundStyle(.secondary)
            case .some(.unreadable): Text("The scorecard is in a form this app does not know").font(.callout).foregroundStyle(.secondary)
            case .some(.card(let c)):
                Picker("Period", selection: $window) {
                    ForEach(c.windows, id: \.window) { Text(ScorecardView.title($0.window)).tag($0.window) }
                }
                .pickerStyle(.menu)
                .accessibilityLabel("Scorecard period")
                if let w = c.windows.first(where: { $0.window == window }) ?? c.windows.first {
                    ForEach(ScorecardView.rows(w.numbers)) { row in
                        HStack(alignment: .firstTextBaseline) {
                            Text(row.label).font(.callout)
                            Spacer()
                            Text(row.value).font(.callout).foregroundStyle(row.value == ScorecardView.notMeasured ? .secondary : .primary)
                        }
                        .accessibilityElement(children: .combine)
                    }
                    HotGraph(window: w)
                }
            }
        }
    }
}

/// The hot times as a graph: time runs left to right across the period, one bar for each spell, memory and CPU apart.
struct HotGraph: View {
    let window: Scorecard.Window

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(ScorecardView.hotCaption(window)).font(.callout)
            if let bars = ScorecardView.bars(window) {
                Canvas { ctx, size in
                    ctx.fill(Path(CGRect(x: 0, y: size.height - 1, width: size.width, height: 1)), with: .color(.secondary))
                    for bar in bars {
                        let h = bar.kind == "memory" ? size.height : size.height * 0.6
                        let x = min(bar.position * size.width, size.width - 3)
                        ctx.fill(Path(CGRect(x: x, y: size.height - 1 - h, width: 3, height: h)), with: .color(bar.kind == "memory" ? .orange : .blue))
                    }
                }
                .frame(height: 36)
                .accessibilityLabel(bars.isEmpty ? "No hot times in this period" : "Hot times: \(bars.map { "\($0.kind) \($0.seconds) seconds" }.joined(separator: ", "))")
                HStack {
                    Text(bars.isEmpty ? "No hot times" : "Orange: memory. Blue: CPU.").font(.system(size: 11)).foregroundStyle(.secondary)
                    Spacer()
                    Text("Start → now").font(.system(size: 11)).foregroundStyle(.secondary)
                }
            }
        }
    }
}

@MainActor
final class MenuBar: NSObject, NSPopoverDelegate {
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
    private let popover = NSPopover()
    private let model: Model
    private let groups: GroupsModel
    private let space: SpaceModel
    private var timer: Timer?

    init(get: @escaping ApiTransport) {
        model = Model(get: get)
        groups = GroupsModel(get: get)
        space = SpaceModel(get: get)
        super.init()
        popover.behavior = .transient
        popover.delegate = self
        popover.contentViewController = NSHostingController(rootView: DashboardView(model: model, groups: groups, space: space))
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
        space.refresh()
        popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
        timer = Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [model, groups, space] _ in Task { @MainActor in model.refresh(); groups.refresh(); space.refresh() } }
    }

    func popoverDidClose(_ notification: Notification) {
        timer?.invalidate()
        timer = nil
    }
}

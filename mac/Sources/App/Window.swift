import AppKit
import SwiftUI
import SwarmJanitorCore

// The menu bar window, look B ("right now first"): what Run now would do on top, then the counts, then the space saved
// over the period picked. A front end only: it reads GET /v1/state, /v1/counts, /v1/plan and /v1/scorecard on api.sock,
// and Run now sends POST /v1/run. Read again every few seconds while the window is open.

@MainActor
final class Model: ObservableObject {
    @Published var snapshot: Dashboard.Snapshot?
    @Published var runMessage: String?
    @Published var period: Dashboard.Period = .day
    @Published var card: ScorecardView.Reading?
    @Published var window = "1d"
    private let get: ApiTransport
    private let post: ApiPoster

    init(get: @escaping ApiTransport, post: @escaping ApiPoster) { self.get = get; self.post = post }

    func refresh() {
        let get = self.get
        Task.detached {
            let snapshot = Dashboard.readAll(get)
            let card = ScorecardView.read(get)
            await MainActor.run { self.snapshot = snapshot; self.card = card }
        }
    }

    func runNow() {
        let post = self.post
        Task.detached {
            let message = Dashboard.run(post)
            await MainActor.run { self.runMessage = message }
            await self.refresh()
        }
    }
}

struct RowView: View {
    let row: Dashboard.Row
    var body: some View {
        HStack {
            Text(row.label)
            Spacer()
            Text(row.value).foregroundStyle(row.value == Dashboard.notMeasured ? .secondary : .primary).monospacedDigit()
        }
        .font(.callout)
        .accessibilityElement(children: .combine)
    }
}

struct SpaceGraph: View {
    let bars: [Dashboard.Bar]
    let chosen: Dashboard.Period

    var body: some View {
        let top = bars.compactMap { $0.bytes }.max() ?? 0
        HStack(alignment: .bottom, spacing: 10) {
            ForEach(bars, id: \.period) { bar in
                VStack(spacing: 3) {
                    Capsule()
                        .fill(bar.period == chosen ? Color.accentColor : Color.secondary.opacity(0.4))
                        .frame(width: 22, height: top > 0 ? max(3, 44 * CGFloat((bar.bytes ?? 0) / top)) : 3)
                        .opacity(bar.bytes == nil ? 0.25 : 1)
                    Text(bar.period.title).font(.caption2).foregroundStyle(.secondary)
                    Text(bar.bytes == nil ? Dashboard.notMeasured : Dashboard.bytes(bar.bytes)).font(.system(size: 9)).foregroundStyle(.secondary)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .frame(maxWidth: .infinity, minHeight: 80, alignment: .bottom)
    }
}

struct DashboardView: View {
    @ObservedObject var model: Model
    @ObservedObject var groups: GroupsModel
    @ObservedObject var space: SpaceModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(model.snapshot.map { Dashboard.headline($0.reading) } ?? "Reading Swarm Janitor…").font(.headline)
            if let snapshot = model.snapshot, snapshot.reading == .engineOff || snapshot.reading == .unreadable {
                Text("The numbers appear when Swarm Janitor answers.").font(.callout).foregroundStyle(.secondary)
            } else if let snapshot = model.snapshot {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Right now").font(.caption).foregroundStyle(.secondary)
                    ForEach(Dashboard.rightNow(snapshot.plan), id: \.self) { Text($0).font(.callout) }
                }
                HStack {
                    Button("Run now") { model.runNow() }.buttonStyle(.borderedProminent)
                    if let message = model.runMessage { Text(message).font(.caption).foregroundStyle(.secondary) }
                }
                Divider()
                ForEach(Dashboard.counts(snapshot), id: \.label) { RowView(row: $0) }
                Divider()
                Picker("Period", selection: $model.period) {
                    ForEach(Dashboard.Period.allCases, id: \.self) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                SpaceGraph(bars: Dashboard.graph(snapshot), chosen: model.period)
                ForEach(Dashboard.saved(snapshot, model.period), id: \.label) { RowView(row: $0) }
            }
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

    init(get: @escaping ApiTransport, post: @escaping ApiPoster) {
        model = Model(get: get, post: post)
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

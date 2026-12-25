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
    private let get: ApiTransport
    private let post: ApiPoster

    init(get: @escaping ApiTransport, post: @escaping ApiPoster) { self.get = get; self.post = post }

    func refresh() {
        let get = self.get
        Task.detached {
            let snapshot = Dashboard.readAll(get)
            await MainActor.run { self.snapshot = snapshot }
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
            Button("Quit Swarm Janitor") { NSApp.terminate(nil) }.buttonStyle(.link)
        }
        .padding(14)
        .frame(width: 300, alignment: .leading)
        .accessibilityElement(children: .contain)
        .onAppear { model.refresh() }
    }
}

@MainActor
final class MenuBar: NSObject, NSPopoverDelegate {
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
    private let popover = NSPopover()
    private let model: Model
    private var timer: Timer?

    init(get: @escaping ApiTransport, post: @escaping ApiPoster) {
        model = Model(get: get, post: post)
        super.init()
        popover.behavior = .transient
        popover.delegate = self
        popover.contentViewController = NSHostingController(rootView: DashboardView(model: model))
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
        popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
        timer = Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [model] _ in Task { @MainActor in model.refresh() } }
    }

    func popoverDidClose(_ notification: Notification) {
        timer?.invalidate()
        timer = nil
    }
}

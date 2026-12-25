import SwiftUI
import SwarmJanitorCore

// The three groups of folders (can be cleared now, waiting for the backstop, never cleared), each item with its reason.
// A front end only: the read is GET /v1/items on api.sock, made by ItemGroups.read.

@MainActor
final class GroupsModel: ObservableObject {
    @Published var groups: [ItemGroups.Group] = []
    private let get: ApiTransport

    init(get: @escaping ApiTransport) { self.get = get }

    func refresh() {
        let get = self.get
        Task.detached {
            let groups = ItemGroups.read(get)
            await MainActor.run { self.groups = groups }
        }
    }
}

struct ItemGroupsView: View {
    @ObservedObject var model: GroupsModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(model.groups, id: \.name) { group in
                VStack(alignment: .leading, spacing: 2) {
                    Text(ItemGroups.heading(group)).font(.subheadline.bold())
                    ForEach(ItemGroups.lines(group), id: \.self) { Text($0).font(.caption).foregroundStyle(.secondary).lineLimit(2) }
                }
                .accessibilityElement(children: .combine)
            }
        }
    }
}

import SwiftUI
import Combine
import UniformTypeIdentifiers

@main
struct Cueframe: App {
    var body: some Scene { WindowGroup { Editor().preferredColorScheme(.dark).tint(.mint) } }
}

struct CopyDocument: FileDocument {
    static let readableContentTypes = [UTType.json]
    let data: Data
    init(text: String) { data = Data(text.utf8) }
    init(configuration: ReadConfiguration) throws {
        guard let bytes = configuration.file.regularFileContents else { throw CocoaError(.fileReadCorruptFile) }
        data = bytes
    }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: data)
    }
}

final class EditorModel: ObservableObject {
    struct Story: Decodable {
        struct Chapter: Decodable, Identifiable { let id, name: String }
        struct Clip: Decodable { let track, clip, label: String }
        let title, draft, review: String
        let scenes: [Chapter]
        let clips: [Clip]
        let changed: Bool
    }
    @Published var original = ""
    @Published var story: Story?
    @Published var selected: String?
    @Published var opening = false
    @Published var exporting = false
    @Published var problem = ""

    func edit(source: String, draft: String? = nil, scene: String? = nil,
              clip: Story.Clip? = nil, edge: String = "") {
        do {
            var request: [String: Any] = ["original": source]
            request["draft"] = draft
            request["scene"] = scene
            if let clip { request["trim"] = ["track":clip.track, "clip":clip.clip, "edge":edge] }
            let bytes = try JSONSerialization.data(withJSONObject: request)
            guard let reply = bytes.withUnsafeBytes({ buffer in
                cueframe_edit(buffer.bindMemory(to: UInt8.self).baseAddress, buffer.count)
            }) else { throw CocoaError(.fileReadCorruptFile) }
            defer { cueframe_free(reply) }
            let data = Data(String(cString: reply).utf8)
            if let message = try JSONSerialization.jsonObject(with: data) as? [String:String],
               let error = message["error"] { problem = error; return }
            story = try JSONDecoder().decode(Story.self, from: data)
            original = source
            selected = scene
            problem = ""
        } catch { problem = error.localizedDescription }
    }

}

struct Editor: View {
    @StateObject private var model = EditorModel()
    var body: some View {
        NavigationStack {
            List {
                Section {
                    Button("Open project.json") { model.opening = true }.disabled(model.story?.changed == true)
                    Text("Metadata only. Playback, recording, generation and rendering are unavailable.")
                        .font(.footnote).foregroundStyle(.secondary)
                    if !model.problem.isEmpty { Text(model.problem).foregroundStyle(.orange) }
                }
                if let story = model.story {
                    Section("Story") {
                        Picker("Scene", selection: Binding(get: { model.selected }, set: { value in
                            model.edit(source: model.original, draft: story.draft, scene: value)
                        })) {
                            Text("All scenes").tag(String?.none)
                            ForEach(story.scenes) { chapter in Text(chapter.name).tag(Optional(chapter.id)) }
                        }
                        ForEach(story.clips, id: \.clip) { clip in
                            VStack(alignment: .leading) {
                                Text(clip.label)
                                HStack {
                                    Button("Trim start 0.1s") {
                                        model.edit(source: model.original, draft: story.draft, scene: model.selected, clip: clip, edge: "start")
                                    }
                                    Button("Trim end 0.1s") {
                                        model.edit(source: model.original, draft: story.draft, scene: model.selected, clip: clip, edge: "end")
                                    }
                                }.buttonStyle(.bordered).controlSize(.large)
                            }
                        }
                    }
                    Section("Review draft") {
                        Text(story.review)
                        if story.changed {
                            Button("Export copy") { model.exporting = true }
                            Button("Discard edits", role: .destructive) { model.edit(source: model.original) }
                        }
                    }
                }
            }.navigationTitle(model.story?.title ?? "Cueframe")
        }
        .fileImporter(isPresented: $model.opening, allowedContentTypes: [.json]) { result in
            do {
                let url = try result.get()
                let access = url.startAccessingSecurityScopedResource()
                defer { if access { url.stopAccessingSecurityScopedResource() } }
                model.edit(source: try String(contentsOf: url, encoding: .utf8))
            } catch { model.problem = error.localizedDescription }
        }
        .fileExporter(isPresented: $model.exporting, document: CopyDocument(text: model.story?.draft ?? ""),
                      contentType: .json, defaultFilename: "Cueframe draft") { result in
            if case .failure(let error) = result { model.problem = error.localizedDescription }
        }
    }
}

import SwiftUI
import WidgetKit

private struct QuickNoteEntry: TimelineEntry {
    let date: Date
}

private struct QuickNoteProvider: TimelineProvider {
    func placeholder(in context: Context) -> QuickNoteEntry {
        QuickNoteEntry(date: .now)
    }

    func getSnapshot(in context: Context, completion: @escaping (QuickNoteEntry) -> Void) {
        completion(placeholder(in: context))
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<QuickNoteEntry>) -> Void) {
        completion(Timeline(entries: [placeholder(in: context)], policy: .never))
    }
}

private struct QuickNoteView: View {
    private var label: some View {
        VStack(alignment: .leading, spacing: 10) {
            Image(systemName: "square.and.pencil")
                .font(.title2)
                .accessibilityHidden(true)
            Text("New handwritten note")
                .font(.headline)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
    }

    var body: some View {
        if #available(iOS 17.0, *) {
            label
                .containerBackground(.fill.tertiary, for: .widget)
                .widgetURL(URL(string: "nocturne://quick-note"))
        } else {
            label
                .padding()
                .background(Color(uiColor: .secondarySystemBackground))
                .widgetURL(URL(string: "nocturne://quick-note"))
        }
    }
}

@main
struct QuickNoteWidget: Widget {
    private let kind = "NocturneQuickNote"

    var body: some WidgetConfiguration {
        StaticConfiguration(kind: kind, provider: QuickNoteProvider()) { _ in
            QuickNoteView()
        }
        .configurationDisplayName("Quick Note")
        .description("Open a blank Nocturne page with the pen ready.")
        .supportedFamilies([.systemSmall])
    }
}

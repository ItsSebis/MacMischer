import SwiftUI
import UIKit

/// One page: strips side by side (scrolling sideways when they do not fit), with the banner on top.
struct PageView: View {
    @Environment(AppModel.self) private var model
    @AppStorage(Preference.keepScreenOn) private var keepScreenOn = true
    let index: Int

    var body: some View {
        VStack(spacing: 0) {
            if let page = model.page, page.index == index, model.pageState != nil {
                banner(page)
                GeometryReader { geo in
                    let n = CGFloat(max(page.strips.count, 1))
                    let width = min(150, max(92, (geo.size.width - 20 - 8 * (n - 1)) / n))
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(page.strips) { strip in
                                StripView(strip: strip, onBus: page.bus != nil, meters: page.meters)
                                    .frame(width: width)
                            }
                        }
                        .padding(10)
                        .frame(minWidth: geo.size.width, minHeight: geo.size.height)
                    }
                    .scrollBounceBehavior(.basedOnSize)
                }
                .opacity(model.controlsEnabled ? 1 : 0.4)
                .allowsHitTesting(model.controlsEnabled)
            } else {
                Spacer()
                ProgressView()
                Spacer()
            }
        }
        .background(Palette.background)
        .navigationTitle(model.pages.indices.contains(index) ? model.pages[index].name : "Page")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear {
            model.open(page: index)
            UIApplication.shared.isIdleTimerDisabled = keepScreenOn // a mixer page must not dim mid-song
        }
        .onDisappear {
            model.leavePage(index)
            UIApplication.shared.isIdleTimerDisabled = false
        }
        .onChange(of: keepScreenOn) { _, on in UIApplication.shared.isIdleTimerDisabled = on }
    }

    @ViewBuilder private func banner(_ page: Page) -> some View {
        if model.reconnecting {
            Label("Reconnecting to \(model.server?.name ?? "MacMischer")…", systemImage: "arrow.triangle.2.circlepath")
                .bannerStyle(Palette.yellow.opacity(0.8))
        } else if !model.controlsEnabled {
            Text("Mixer not connected")
                .bannerStyle(Palette.clip)
        } else if let bus = page.bus {
            Text("Your mix → \(bus)")
                .bannerStyle(Palette.accent)
        }
    }
}

private extension View {
    func bannerStyle(_ color: Color) -> some View {
        font(.subheadline.weight(.semibold))
            .foregroundStyle(.white)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 6)
            .background(color.opacity(0.85))
    }
}

/// Name, dB readout, fader with meters, mute.
struct StripView: View {
    @Environment(AppModel.self) private var model
    let strip: StripInfo
    let onBus: Bool
    let meters: Bool

    var body: some View {
        VStack(spacing: 8) {
            Text(strip.name.isEmpty ? strip.id : strip.name)
                .font(.footnote.weight(.semibold))
                .lineLimit(1)
                .minimumScaleFactor(0.7)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 6)
                .background(Color(hex: strip.color).opacity(0.35), in: .rect(cornerRadius: 8))
            Text("\(model.dbLabel(of: strip.id)) dB")
                .font(.callout.monospacedDigit())
                .foregroundStyle(Palette.text)
            HStack(spacing: 6) {
                FaderView(id: strip.id, name: strip.name)
                if meters {
                    MeterView(id: strip.id)
                    if strip.stereo { MeterView(id: strip.id + ":R") }
                }
            }
            Button {
                model.toggleMute(strip.id)
            } label: {
                Text(onBus ? "Mute ch" : "Mute")
                    .font(.subheadline.bold())
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 14)
                    .foregroundStyle(model.muted(strip.id) ? .white : Palette.text)
                    .background(model.muted(strip.id) ? Palette.clip : Palette.panel, in: .rect(cornerRadius: 12))
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Mute \(strip.name)")
            .accessibilityAddTraits(model.muted(strip.id) ? .isSelected : [])
            if onBus {
                Text("affects everyone").font(.caption2).foregroundStyle(Palette.dim)
            }
        }
        .padding(8)
        .background(Palette.panel.opacity(0.5), in: .rect(cornerRadius: 14))
    }
}

/// Relative-drag fader: movement counts from where the finger went down, so it never jumps to the
/// finger. The track ends at the page's cap (marked in red). Double tap: 0 dB or the cap.
struct FaderView: View {
    @Environment(AppModel.self) private var model
    let id: String
    let name: String

    @AppStorage(Preference.haptics) private var hapticsOn = true
    @State private var start: Double?
    @State private var lastTap: Date = .distantPast
    private let inset: CGFloat = 14
    private let selection = UISelectionFeedbackGenerator()
    private let impact = UIImpactFeedbackGenerator(style: .medium)

    var body: some View {
        GeometryReader { geo in
            let track = max(1, geo.size.height - 2 * inset)
            let v = model.level(of: id) ?? 0
            let y = { (value: Double) in inset + track * (1 - value) }
            ZStack(alignment: .top) {
                RoundedRectangle(cornerRadius: 3).fill(Palette.track)
                    .frame(width: 6)
                    .padding(.vertical, inset)
                RoundedRectangle(cornerRadius: 3).fill(Palette.accent)
                    .frame(width: 6, height: track * v)
                    .offset(y: y(v))
                if model.cap < 1 {
                    Rectangle().fill(Palette.clip)
                        .frame(height: 2)
                        .padding(.horizontal, 4)
                        .offset(y: y(model.cap) - 1)
                }
                Rectangle().fill(Palette.dim.opacity(0.6))
                    .frame(width: 18, height: 1)
                    .offset(x: -16, y: y(FaderLaw.unity))
                RoundedRectangle(cornerRadius: 6)
                    .fill(model.dragging.contains(id) ? Palette.accent : Palette.thumb)
                    .frame(height: 26)
                    .padding(.horizontal, 2)
                    .shadow(radius: 2)
                    .offset(y: y(v) - 13)
            }
            .frame(maxWidth: 70)
            .frame(maxWidth: .infinity)
            .contentShape(.rect)
            .gesture(drag(track: track))
        }
        .accessibilityElement()
        .accessibilityLabel("\(name) level")
        .accessibilityValue("\(model.dbLabel(of: id)) dB")
        .accessibilityAdjustableAction { dir in
            let v = model.level(of: id) ?? 0
            model.beginDrag(id)
            model.drag(id, to: v + (dir == .increment ? 0.01 : -0.01))
            model.endDrag(id)
        }
    }

    private func drag(track: CGFloat) -> some Gesture {
        DragGesture(minimumDistance: 0)
            .onChanged { g in
                if start == nil {
                    start = model.level(of: id) ?? 0
                    model.beginDrag(id)
                    selection.prepare()
                }
                let old = model.level(of: id) ?? 0
                let new = min(model.cap, max(0, (start ?? 0) - g.translation.height / track))
                model.drag(id, to: new)
                haptics(from: old, to: new)
            }
            .onEnded { g in
                start = nil
                model.endDrag(id)
                // A short touch without movement is a tap; two within 350 ms reset the level.
                guard hypot(g.translation.width, g.translation.height) <= 8 else { lastTap = .distantPast; return }
                let now = Date.now
                if now.timeIntervalSince(lastTap) < 0.35 {
                    lastTap = .distantPast
                    model.resetLevel(id)
                    if hapticsOn { selection.selectionChanged() }
                } else {
                    lastTap = now
                }
            }
    }

    /// A light tick when passing 0 dB, a firmer bump on reaching the cap.
    private func haptics(from old: Double, to new: Double) {
        guard hapticsOn else { return }
        let u = FaderLaw.unity
        if (old < u) != (new < u), model.cap >= u {
            selection.selectionChanged()
        }
        if model.cap < 1, new >= model.cap, old < model.cap {
            impact.impactOccurred()
        }
    }
}

/// One meter bar: -60…0 dB, green / yellow above -12 / red above -3, with a 1 s peak hold.
struct MeterView: View {
    @Environment(AppModel.self) private var model
    let id: String

    var body: some View {
        // Redrawn every frame so the bar glides between the ~10 Hz updates.
        TimelineView(.animation(minimumInterval: 1.0 / 60)) { tl in
        GeometryReader { geo in
            let db = model.glides[id]?.value(at: tl.date) ?? MeterGlide.floor
            let f = PeakHold.fraction(db)
            let peak = model.peak(of: id, now: tl.date)
            ZStack(alignment: .bottom) {
                RoundedRectangle(cornerRadius: 3).fill(Palette.meterBack)
                Rectangle().fill(color(MeterLevel(db: db)))
                    .frame(height: geo.size.height * f)
                if peak > 0.01 {
                    Rectangle().fill(.white)
                        .frame(height: 2)
                        .offset(y: -(geo.size.height - 2) * peak)
                }
            }
            .clipShape(.rect(cornerRadius: 3))
        }
        }
        .frame(width: 12)
        .padding(.vertical, 14)
        .accessibilityHidden(true)
    }

    private func color(_ l: MeterLevel) -> Color {
        switch l {
        case .normal: Palette.green
        case .high: Palette.yellow
        case .clip: Palette.clip
        }
    }
}

/// The web page's colours, so both remotes look alike.
enum Palette {
    static let background = Color(hex: "#16171a")
    static let panel = Color(hex: "#202226")
    static let text = Color(hex: "#e6e6e6")
    static let dim = Color(hex: "#8a8d93")
    static let accent = Color(hex: "#4cc2ff")
    static let clip = Color(hex: "#ff4d4d")
    static let green = Color(hex: "#3dd66b")
    static let yellow = Color(hex: "#f2c94c")
    static let track = Color(hex: "#33363c")
    static let thumb = Color(hex: "#d8d8d8")
    static let meterBack = Color(hex: "#0e0f11")
}

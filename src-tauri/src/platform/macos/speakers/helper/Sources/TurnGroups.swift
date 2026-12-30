import Accelerate
import FluidAudio
import Foundation

// A ten-second local speaker mask can span several different people in quick exchanges.
// Look for a better split using a fresh embedding per isolated turn. Never enroll overlap.
private struct TurnGroup {
    let count: Int
    let sources: [Int: Int]
    let weight: Double
    let center: [Float]
    let rho: [Double]

    init(source: Int, voice: [Float], features: [Double], seconds: Double) {
        // Cap the influence of one utterance at the two seconds used to learn a
        // speaker in a ten-second FluidAudio window.
        count = 1
        sources = [source: 1]
        let mass = min(2, seconds)
        weight = mass
        center = voice
        rho = features.map { $0 * mass }
    }

    init(_ a: Self, _ b: Self) {
        sources = a.sources.merging(b.sources, uniquingKeysWith: +)
        count = a.count + b.count
        let mass = a.weight + b.weight
        weight = mass
        let f = Float(a.weight / mass)
        center = zip(a.center, b.center).map { f * $0 + (1 - f) * $1 }
        rho = vDSP.add(a.rho, b.rho)
    }

    // Ward's increase in within-cluster variance. Embeddings from embedSpans have unit length.
    func cost(_ other: Self) -> Double {
        let d = vDSP.distanceSquared(center, other.center)
        return Double(d) * weight * other.weight / (weight + other.weight)
    }

    // Log marginal likelihood up to constants common to every partition. PldaRho
    // already includes sqrt(psi). Only the sufficient statistics need merging.
    func evidence(_ psi: [Double]) -> Double {
        var score = 0.0
        for (r, p) in zip(rho, psi) {
            let precision = 1 + weight * p
            score += r * r / precision - log(precision)
        }
        return score
    }

    // A split should keep evidence of its parent voice. If the measurements
    // disagree or two new centers represent the same voice, retain the original.
    func distinct(from others: ArraySlice<Self>) -> Bool {
        // Same normalized Euclidean threshold as transcribe::voices (pyannote 3.1).
        let distance: Float = 0.7045654963945799
        return (sources.values.max() ?? 0) * 2 > count
            && others.allSatisfy { cosine(center, $0.center) < 1 - distance * distance / 2 }
    }

    static func split(_ observations: [Self], psi: [Double], current: Int) -> [[Float]]? {
        // The same small-cluster rule as voices::cluster, with at least two
        // independent turns for a split. A single outlier is never another person.
        let minimum = max(2, min(12, Int((Double(observations.count) / 10).rounded())))
        guard observations.count / minimum > current else { return nil }
        var groups = observations
        var distances = groups.map { a in groups.map { b in a.cost(b) } }
        var best: [[Float]] = []
        var high = -Double.infinity
        while true {
            // Keep the same ceiling on new voices as transcribe::voices.
            if groups.count <= 24 && groups.allSatisfy({ $0.count >= minimum }) {
                let score = groups.reduce(0.0) { $0 + $1.evidence(psi) }
                if score > high && (groups.count <= current || groups.indices.allSatisfy({ groups[$0].distinct(from: groups.prefix($0)) })) {
                    high = score
                    best = groups.map(\.center)
                }
            }
            guard groups.count > 1 else { break }
            var a = 0, b = 1
            for j in 1..<groups.count {
                for i in 0..<j where distances[j][i] < distances[b][a] {
                    a = i
                    b = j
                }
            }
            groups[a] = Self(groups[a], groups[b])
            groups.remove(at: b)
            distances.remove(at: b)
            for i in groups.indices {
                distances[i].remove(at: b)
                distances[max(a, i)][min(a, i)] = groups[a].cost(groups[i])
            }
        }
        return best.count > current ? best : nil
    }
}

struct VoiceTurns {
    static let minimum = 0.2
    // Keep the search bounded like MAX_OBSERVATIONS in transcribe::voices.
    private static let maxObservations = 400
    var turns: [[Int]] = []
    var voices: [(Int, [Float])] = []

    init() {}

    init(_ result: DiarizationResult) {
        voices = (result.speakerDatabase ?? [:]).compactMap { id, center in speakerIndex(id).map { ($0, center) } }
        turns = result.segments.compactMap { segment in
            guard let speaker = speakerIndex(segment.speakerId), segment.endTimeSeconds > segment.startTimeSeconds else { return nil }
            return [Int((segment.startTimeSeconds * 1000).rounded()), Int((segment.endTimeSeconds * 1000).rounded()), speaker]
        }
    }

    /// Find the longest stretch of each turn on which no other speaker is active.
    /// Keep up to two seconds on each side of its midpoint, away from turn changes.
    static func isolated(_ ranges: [Range<Double>]) -> [(Int, Range<Double>)] {
        var best = [Int: Range<Double>]()
        let edges = ranges.enumerated().flatMap { i, span in [(span.lowerBound, i), (span.upperBound, i)] }
        var active = Set<Int>()
        var start = 0.0
        for (end, i) in edges.sorted(by: { $0.0 < $1.0 }) {
            if active.count == 1, let only = active.first, end - start >= minimum {
                let length = best[only].map { $0.upperBound - $0.lowerBound } ?? 0
                if end - start > length { best[only] = start..<end }
            }
            if active.remove(i) == nil { active.insert(i) }
            start = end
        }
        return best.keys.sorted().compactMap { index in
            guard let span = best[index] else { return nil }
            let mid = (span.lowerBound + span.upperBound) / 2
            return (index, max(span.lowerBound, mid - 2)..<min(span.upperBound, mid + 2))
        }
    }

    mutating func refine(_ result: DiarizationResult, stream: Stream, manager: OfflineDiarizerManager, plda: PLDATransform) async throws {
        guard turns.count == result.segments.count, !voices.isEmpty else { return }
        let heard = Double(stream.sampleCount) / rate
        let spans = Self.isolated(result.segments.map {
            min(heard, Double($0.startTimeSeconds))..<min(heard, Double($0.endTimeSeconds))
        })
        guard spans.count >= 2 * (voices.count + 1) else { return }
        // Bound the Ward search even for multi-hour meetings. Assign all turns
        // to the selected centers, including those between the training points.
        let n = min(Self.maxObservations, spans.count)
        let sample = (0..<n).map { $0 * spans.count / n }
        let training = try await manager.embedSpans(audioSource: stream, spans: sample.map { spans[$0].1 })
        guard training.count == n, training.allSatisfy({ $0.count == 256 && $0.allSatisfy(\.isFinite) }) else { return }
        let rho = try await plda.transform(training)
        let psi = plda.phiParameters
        guard rho.count == n, rho.allSatisfy({ $0.count == psi.count && $0.allSatisfy(\.isFinite) }) else { return }
        let observed = sample.indices.map { i in
            let (turn, span) = spans[sample[i]]
            return TurnGroup(source: turns[turn][2], voice: training[i], features: rho[i], seconds: span.upperBound - span.lowerBound)
        }
        guard let centers = TurnGroup.split(observed, psi: psi, current: voices.count) else { return }
        var vectors = Dictionary(uniqueKeysWithValues: zip(sample, training))
        if n < spans.count {
            let rest = spans.indices.filter { vectors[$0] == nil }
            let other = try await manager.embedSpans(audioSource: stream, spans: rest.map { spans[$0].1 })
            guard other.count == rest.count, other.allSatisfy({ $0.allSatisfy(\.isFinite) }) else { return }
            for (i, vector) in zip(rest, other) { vectors[i] = vector }
        }
        var weight = [Int: [Int: Double]]()
        var chosen = [Int: Int]()
        for (index, (i, span)) in spans.enumerated() {
            guard let vector = vectors[index] else { return }
            let scores = centers.map { cosine($0, vector) }
            guard let person = scores.indices.max(by: { scores[$0] < scores[$1] }) else { return }
            chosen[i] = person
            weight[turns[i][2], default: [:]][person, default: 0] += span.upperBound - span.lowerBound
        }
        // Preserve each original speaker for turns with no clean speech. Revert
        // a whole overlapping exchange if two simultaneous turns would merge.
        let home = weight.compactMapValues { votes in
            votes.max { $0.value == $1.value ? $0.key > $1.key : $0.value < $1.value }?.key
        }
        let fallback = turns.compactMap { home[$0[2]] }
        guard fallback.count == turns.count, Set(fallback).count == voices.count else { return }
        var labels = fallback
        var start = 0
        while start < turns.count {
            var stop = start, end = turns[start][1], seen = [Int: Int](), conflict = false
            repeat {
                let label = chosen[stop] ?? fallback[stop]
                if let previous = seen[label], previous > turns[stop][0] { conflict = true }
                labels[stop] = label
                seen[label] = turns[stop][1]
                end = max(end, turns[stop][1])
                stop += 1
            } while stop < turns.count && turns[stop][0] < end
            if conflict { labels[start..<stop] = fallback[start..<stop] }
            start = stop
        }
        guard Set(labels).count == centers.count else { return }
        for i in turns.indices { turns[i][2] = labels[i] }
        voices = Array(centers.enumerated())
    }
}

extension VoiceTurns {
    /// The two detectors number speakers independently. Match their slots
    /// one-to-one on solo speech before consulting the overlap detector.
    /// Never change a solo turn or merge two simultaneous speakers.
    static func reconcile(_ original: [[Int]], _ other: [[Int]]) -> [[Int]] {
        func examples(_ turns: [[Int]]) -> [DERSpeakerSegment] {
            let spans = turns.map { Double($0[0]) / 1000..<Double($0[1]) / 1000 }
            return isolated(spans).map { i, span in
                DERSpeakerSegment(speaker: String(turns[i][2]), start: span.lowerBound, end: span.upperBound)
            }
        }
        let mapping = DiarizationDER.compute(ref: examples(original), hyp: examples(other)).mapping
        let aligned = other.compactMap { t -> [Int]? in
            guard let id = mapping[String(t[2])].flatMap(Int.init) else { return nil }
            return [t[0], t[1], id]
        }
        guard aligned.count == other.count else { return original }

        // Walk exact boundaries. A slot can change during one long exchange.
        // Keep the original decision unless both models heard an overlap.
        var edges: [(Int, Int, Int)] = []
        for (source, turns) in [original, aligned].enumerated() {
            for t in turns {
                edges.append((t[0], source, t[2]))
                edges.append((t[1], source, t[2]))
            }
        }
        var active = [Set<Int>(), Set<Int>()]
        var first = 0, result = [[Int]](), last = [Int: Int]()
        for (end, source, speaker) in edges.sorted(by: { $0.0 < $1.0 }) {
            if end > first {
                let use = active[0].count == 2 && active[1].count == 2 ? 1 : 0
                for id in active[use].sorted() {
                    if let i = last[id], result[i][1] == first {
                        result[i][1] = end
                    } else {
                        last[id] = result.count
                        result.append([first, end, id])
                    }
                }
            }
            if active[source].remove(speaker) == nil { active[source].insert(speaker) }
            first = end
        }
        // Keep the wire limit and every original speaker, even on long calls.
        guard result.count <= 16_384, last.count == Set(original.map { $0[2] }).count else { return original }
        return result
    }

    /// An independent overlap detector can recover simultaneous voices even if the first
    /// pass saw only one person. Replace the full timeline only when it finds more
    /// speakers and most turns cross. Otherwise keep the primary model's solo speech.
    mutating func checkOverlap(stream: Stream, detector: Nemotron3Diarizer, manager: OfflineDiarizerManager) async throws {
        let count = Set(turns.map { $0[2] }).count
        guard count < detector.config.numSpeakers else { return }
        // Replay in bounded chunks so a long call never needs a second full-size audio buffer.
        detector.reset()
        var probabilities = [Float]()
        for start in stride(from: 0, to: stream.sampleCount, by: maxSamples) {
            let end = min(start + maxSamples, stream.sampleCount)
            detector.appendAudio(stream.samples[start..<end].map { Float($0) / 32_767 })
            for chunk in try detector.processBufferedAudio() { probabilities += chunk.probabilities }
        }
        for chunk in try detector.finishStream() { probabilities += chunk.probabilities }
        let segments = Nemotron3Diarizer.segments(probabilities: probabilities, frameCount: detector.streamedFrameCount)
        let detected = Set(segments.map(\.speakerIndex)).count
        let heard = Double(stream.sampleCount) / rate
        let spans = segments.map { min(heard, Double($0.startSeconds))..<min(heard, Double($0.endSeconds)) }
        let proposed: [[Int]] = zip(segments, spans).compactMap { part, span in
            let start = Int((span.lowerBound * 1000).rounded()), end = Int((span.upperBound * 1000).rounded())
            return start < end ? [start, end, part.speakerIndex] : nil
        }
        if detected <= count {
            if detected >= 2 && zip(turns, turns.dropFirst()).contains(where: { $0[1] > $1[0] }) {
                turns = Self.reconcile(turns, proposed)
            }
            return
        }
        var through = 0.0, overlapping = 0
        for (i, span) in spans.enumerated() {
            if through > span.lowerBound || (i + 1 < spans.count && spans[i+1].lowerBound < span.upperBound) {
                overlapping += 1
            }
            through = max(through, span.upperBound)
        }
        guard overlapping * 2 > spans.count else { return }
        // A slot without solo speech is usable for the timeline but cannot identify a future phrase.
        var clean = [Int: Range<Double>]()
        for (index, span) in Self.isolated(spans) {
            let key = segments[index].speakerIndex
            let length = clean[key].map { $0.upperBound - $0.lowerBound } ?? 0
            if span.upperBound - span.lowerBound > length { clean[key] = span }
        }
        let examples = clean.sorted { $0.key < $1.key }
        let vectors = examples.isEmpty ? [] : try await manager.embedSpans(audioSource: stream, spans: examples.map(\.value))
        voices = Array(zip(examples.map(\.key), vectors))
        turns = proposed
    }
}

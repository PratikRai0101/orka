package health

import (
	"math"
	"time"
)

// Older API slots and monitor snapshots supply buckets without exact totals.
type latencySample struct {
	Samples    uint64 `json:"samples"`
	TotalNanos uint64 `json:"totalNanos"`
	MaxNanos   uint64 `json:"maxNanos"`
}

func (sample latencySample) validFor(requests uint64) bool {
	if sample.Samples != requests || sample.TotalNanos < sample.MaxNanos {
		return false
	}
	if sample.MaxNanos == 0 {
		return sample.TotalNanos == 0
	}
	return (sample.TotalNanos-1)/sample.MaxNanos < sample.Samples
}

func (sample *latencySample) add(other latencySample) bool {
	if math.MaxUint64-sample.TotalNanos < other.TotalNanos || math.MaxUint64-sample.Samples < other.Samples {
		return false
	}
	sample.Samples += other.Samples
	sample.TotalNanos += other.TotalNanos
	sample.MaxNanos = max(sample.MaxNanos, other.MaxNanos)
	return true
}

type LatencySummary struct {
	P50Millis     *int     `json:"p50Millis"`
	P95Millis     *int     `json:"p95Millis"`
	P99Millis     *int     `json:"p99Millis"`
	AverageMillis *float64 `json:"averageMillis"`
	MaxMillis     *float64 `json:"maxMillis"`
}

func durationMillis(nanos uint64) float64 {
	return float64(nanos) / float64(time.Millisecond)
}

func (c Counts) summarizeLatency() LatencySummary {
	var summary LatencySummary
	if c.Requests == 0 {
		return summary
	}
	if c.latency.validFor(c.Requests) {
		average := durationMillis(c.latency.TotalNanos) / float64(c.Requests)
		maximum := durationMillis(c.latency.MaxNanos)
		summary.AverageMillis, summary.MaxMillis = &average, &maximum
	}
	if c.hasLatencyBuckets() {
		summary.P50Millis = c.percentile(c.Requests - c.Requests/2)
		summary.P95Millis = c.percentile(c.Requests - c.Requests/20)
		summary.P99Millis = c.percentile(c.Requests - c.Requests/100)
	}
	return summary
}

func (c Counts) p95() *int {
	if !c.hasLatencyBuckets() {
		return nil
	}
	return c.percentile(c.Requests - c.Requests/20)
}

func (c Counts) hasLatencyBuckets() bool {
	if c.Requests == 0 {
		return false
	}
	remaining := c.Requests
	for _, bucket := range c.Latency {
		if bucket > remaining {
			return false
		}
		remaining -= bucket
	}
	return remaining == 0
}

func (c Counts) percentile(rank uint64) *int {
	for i, bound := range latencyBounds {
		if c.Latency[i] >= rank {
			return &bound
		}
		rank -= c.Latency[i]
	}
	return nil // The last bucket has no finite upper bound.
}

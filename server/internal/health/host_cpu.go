package health

import (
	"io"
	"math"
	"os"
	"strconv"
	"strings"
)

// Linux reports schedulable tasks here, including threads.
type HostProcesses struct {
	Runnable *uint64 `json:"runnable,omitempty"`
	Total    *uint64 `json:"total,omitempty"`
	Blocked  *uint64 `json:"blocked,omitempty"`
}

type cpuTicks [8]uint64

type hostSampler struct {
	previous *cpuTicks
}

func readProcStat() string {
	const maxStatBytes = 1 << 20
	file, err := os.Open("/proc/stat")
	if err != nil {
		return ""
	}
	defer file.Close()
	raw, err := io.ReadAll(io.LimitReader(file, maxStatBytes+1))
	if err != nil || len(raw) > maxStatBytes {
		return ""
	}
	return string(raw)
}

func (sampler *hostSampler) applyCPU(host *Host, raw string) {
	var current *cpuTicks
	var runnable, blocked *uint64
	cores := 0
	for line := range strings.SplitSeq(raw, "\n") {
		name, value, ok := strings.Cut(line, " ")
		if !ok {
			continue
		}
		switch name {
		case "cpu":
			current = parseCPUTicks(strings.Fields(value))
		case "procs_running":
			runnable = procCount(strings.TrimSpace(value))
		case "procs_blocked":
			blocked = procCount(strings.TrimSpace(value))
		default:
			if suffix, ok := strings.CutPrefix(name, "cpu"); ok && procCount(suffix) != nil {
				cores++
			}
		}
	}
	if cores > 0 {
		host.CPUCores = &cores
	}
	if runnable != nil || blocked != nil {
		if host.Processes == nil {
			host.Processes = &HostProcesses{}
		}
		if runnable != nil {
			host.Processes.Runnable = runnable
		}
		host.Processes.Blocked = blocked
	}
	if current != nil && sampler.previous != nil {
		host.CPUPercent = cpuPercent(*sampler.previous, *current)
	}
	sampler.previous = current
}

func parseCPUTicks(fields []string) *cpuTicks {
	if len(fields) < 4 {
		return nil
	}
	var ticks cpuTicks
	// Guest time is already included in user and nice, so read only the first eight counters.
	for i, field := range fields[:min(len(fields), len(ticks))] {
		value, err := strconv.ParseUint(field, 10, 64)
		if err != nil {
			return nil
		}
		ticks[i] = value
	}
	return &ticks
}

func cpuPercent(previous, current cpuTicks) *float64 {
	const idle, iowait = 3, 4
	var total, busy float64
	for i, value := range current {
		if value < previous[i] {
			return nil
		}
		delta := float64(value - previous[i])
		total += delta
		if i != idle && i != iowait {
			busy += delta
		}
	}
	if total == 0 {
		return nil
	}
	percent := 100 * (busy / total)
	return &percent
}

func procCount(value string) *uint64 {
	n, err := strconv.ParseUint(value, 10, 64)
	if err != nil {
		return nil
	}
	return &n
}

func parseLoadAverage(raw string) (load *float64, processes *HostProcesses) {
	fields := strings.Fields(raw)
	if len(fields) > 0 {
		if value, err := strconv.ParseFloat(fields[0], 64); err == nil && value >= 0 && !math.IsInf(value, 0) {
			load = &value
		}
	}
	if len(fields) > 3 {
		// The fourth field holds runnable/total tasks. The next field is a PID.
		if running, all, ok := strings.Cut(fields[3], "/"); ok {
			processes = &HostProcesses{Runnable: procCount(running), Total: procCount(all)}
			if processes.Runnable == nil && processes.Total == nil {
				processes = nil
			}
		}
	}
	return load, processes
}

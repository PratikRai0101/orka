package health

import "testing"

func TestHostSamplerCPUAndTasks(t *testing.T) {
	const initial = `cpu  100 10 30 200 20 5 9 6 900 700
cpu0 50 5 15 100 10 2 4 3 500 400
cpu3 50 5 15 100 10 3 5 3 400 300
intr 400000
processes 999999
procs_running 2
procs_blocked 0
`
	const next = "cpu  140 15 35 230 30 8 12 10 1900 1700\n"
	var sampler hostSampler
	first := Host{}
	first.Load1, first.Processes = parseLoadAverage("3.25 2.50 1.00 6/123 98765\n")
	sampler.applyCPU(&first, initial)
	if first.CPUPercent != nil || first.CPUCores == nil || *first.CPUCores != 2 || first.Load1 == nil || *first.Load1 != 3.25 {
		t.Fatalf("unexpected first host sample: %+v", first)
	}
	if tasks := first.Processes; tasks == nil || tasks.Runnable == nil || *tasks.Runnable != 2 ||
		tasks.Total == nil || *tasks.Total != 123 || tasks.Blocked == nil || *tasks.Blocked != 0 {
		t.Fatalf("incorrect task counts: %+v", tasks)
	}
	second := Host{}
	second.Load1, second.Processes = parseLoadAverage("0.40 1.25 1.00 3/143 45678\n")
	sampler.applyCPU(&second, next)
	if second.CPUPercent == nil || *second.CPUPercent != 60 || second.CPUCores != nil {
		t.Fatalf("expected 60%% busy over the interval: %+v", second)
	}
	if tasks := second.Processes; tasks == nil || tasks.Runnable == nil || *tasks.Runnable != 3 ||
		tasks.Total == nil || *tasks.Total != 143 || tasks.Blocked != nil {
		t.Fatalf("incorrect loadavg task fallback: %+v", tasks)
	}

	for _, raw := range []string{next, initial, "cpu malformed", initial} {
		sample := Host{}
		sampler.applyCPU(&sample, raw)
		if sample.CPUPercent != nil {
			t.Fatalf("no delta, reset, or missing baseline must stay unavailable: %q", raw)
		}
	}
	last := Host{}
	sampler.applyCPU(&last, next)
	if last.CPUPercent == nil || *last.CPUPercent != 60 {
		t.Fatal("sampling did not recover from a reset")
	}
}

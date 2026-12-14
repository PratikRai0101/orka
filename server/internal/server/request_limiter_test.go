package server

import (
	"net/http"
	"net/http/httptest"
	"strconv"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// clockedLimiter is a limiter whose clock reads start plus *at.
func clockedLimiter(start time.Time, at *time.Duration) *requestLimiter {
	return &requestLimiter{clock: func() time.Time { return start.Add(*at) }}
}

func TestRequestLimiterCountsEachKeyPerMinute(t *testing.T) {
	start := time.Date(2026, 12, 10, 12, 0, 0, 0, time.UTC)
	var now time.Duration
	limiter := clockedLimiter(start, &now)
	request := func(key string, at time.Duration) *httptest.ResponseRecorder {
		t.Helper()
		now = at
		res := httptest.NewRecorder()
		if err := limiter.allow(res, quota{key, 3}); err != nil {
			writeError(res, err)
		}
		return res
	}
	for i := range 3 {
		if res := request("a", time.Duration(i)*time.Second); res.Code != http.StatusOK {
			t.Fatalf("request %d: %d %s", i+1, res.Code, res.Body)
		}
	}
	res := request("a", 10*time.Second+time.Millisecond)
	if res.Code != http.StatusTooManyRequests || res.Header().Get("Retry-After") != "50" {
		t.Fatalf("request over the limit: %d, Retry-After %q", res.Code, res.Header().Get("Retry-After"))
	}
	if res := request("b", 20*time.Second); res.Code != http.StatusOK {
		t.Fatalf("another key shares the count: %d", res.Code)
	}
	// The next window starts every key again.
	if res := request("a", time.Minute); res.Code != http.StatusOK {
		t.Fatalf("next minute: %d", res.Code)
	}
}

func TestRequestLimiterNeverMovesAWindowBack(t *testing.T) {
	var now time.Duration
	limiter := clockedLimiter(time.Date(2026, 12, 10, 12, 0, 0, 0, time.UTC), &now)
	allowed := func(key string, at time.Duration) bool {
		now = at
		return limiter.allow(httptest.NewRecorder(), quota{key, 1}) == nil
	}
	allowed("a", 0)
	if !allowed("b", 61*time.Second) {
		t.Fatal("next window")
	}
	// An earlier reading stays in the current window, and keeps its counts.
	allowed("c", 59*time.Second)
	if allowed("b", 62*time.Second) {
		t.Fatal("b passed its limit within one window")
	}
}

func TestRequestLimiterCountsEveryQuotaOrNone(t *testing.T) {
	var limiter requestLimiter
	allowed := func(quotas ...quota) bool { return limiter.allow(httptest.NewRecorder(), quotas...) == nil }
	if !allowed(quota{"account", 2}, quota{"address", 1}) {
		t.Fatal("first request")
	}
	if allowed(quota{"account", 2}, quota{"address", 1}) {
		t.Fatal("the address had spent its quota")
	}
	if !allowed(quota{"account", 2}) {
		t.Fatal("the refused request spent the account's quota")
	}
	if allowed(quota{"account", 2}) {
		t.Fatal("the account had spent its quota")
	}
}

func TestRequestLimiterBoundsItsKeys(t *testing.T) {
	var now time.Duration
	limiter := clockedLimiter(time.Date(2026, 12, 10, 12, 0, 0, 0, time.UTC), &now)
	for i := range limiterKeys {
		if err := limiter.allow(httptest.NewRecorder(), quota{strconv.Itoa(i), 2}); err != nil {
			t.Fatalf("key %d: %v", i, err)
		}
	}
	res := httptest.NewRecorder()
	if err := limiter.allow(res, quota{"new", 2}); err == nil || res.Header().Get("Retry-After") != "60" {
		t.Fatalf("a new key in a full window: %v, Retry-After %q", err, res.Header().Get("Retry-After"))
	}
	if err := limiter.allow(httptest.NewRecorder(), quota{"0", 2}); err != nil {
		t.Fatalf("a key the window holds: %v", err)
	}
	now = time.Minute
	if err := limiter.allow(httptest.NewRecorder(), quota{"new", 2}); err != nil {
		t.Fatalf("next window: %v", err)
	}
}

// Run with -race: requests from many goroutines share one count.
func TestRequestLimiterCountsConcurrentRequests(t *testing.T) {
	var limiter requestLimiter
	var allowed atomic.Int64
	var wg sync.WaitGroup
	for range 32 {
		wg.Go(func() {
			for range 100 {
				if limiter.allow(httptest.NewRecorder(), quota{"shared", 1000}, quota{"other", 3200}) == nil {
					allowed.Add(1)
				}
			}
		})
	}
	wg.Wait()
	if allowed.Load() != 1000 {
		t.Fatalf("allowed %d requests, want 1000", allowed.Load())
	}
}

func TestLimitAddressFollowsTrustProxy(t *testing.T) {
	request := func(remote, forwarded string) *http.Request {
		r := httptest.NewRequest(http.MethodGet, "/", nil)
		r.RemoteAddr = remote
		r.Header.Set("X-Forwarded-For", forwarded)
		return r
	}
	for _, tc := range []struct {
		remote, forwarded string
		trustProxy        bool
		want              string
	}{
		{"192.0.2.1:4000", "203.0.113.9", false, "192.0.2.1"},
		{"192.0.2.1:4000", "198.51.100.7, 203.0.113.9", true, "203.0.113.9"},
		{"192.0.2.1:4000", "not an address", true, "192.0.2.1"},
		// One client usually holds a whole IPv6 /64.
		{"[2001:db8:1:2:3:4:5:6]:4000", "", false, "2001:db8:1:2::"},
		{"192.0.2.1:4000", "2001:db8:1:2:ffff::1", true, "2001:db8:1:2::"},
	} {
		if got := limitAddress(request(tc.remote, tc.forwarded), AuthSettings{TrustProxy: tc.trustProxy}); got != tc.want {
			t.Errorf("%s via %q, trust proxy %v: %s, want %s", tc.remote, tc.forwarded, tc.trustProxy, got, tc.want)
		}
	}
}

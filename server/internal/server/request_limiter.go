package server

import (
	"math"
	"net"
	"net/http"
	"strconv"
	"sync"
	"time"
)

// limiterKeys bounds the keys that one window holds, at about 10 MB. Once a
// window is full, a key it hasn't seen waits for the next window.
const limiterKeys = 100_000

// requestLimiter counts requests per key in fixed one-minute windows, in this
// process only. Every key starts again when a window ends, so it holds only
// the keys seen within one minute.
type requestLimiter struct {
	mu     sync.Mutex
	clock  func() time.Time // time.Now, unless a test sets it
	start  time.Time
	counts map[string]int
}

// quota is a key and the requests it may make in one window.
type quota struct {
	key   string
	limit int
}

// allow counts a request against every quota, or against none of them when
// one is spent or the window is full: then it refuses with 429 and
// Retry-After. It reads the time under its lock, so a window never moves back.
func (l *requestLimiter) allow(w http.ResponseWriter, quotas ...quota) error {
	l.mu.Lock()
	defer l.mu.Unlock()
	now := time.Now()
	if l.clock != nil {
		now = l.clock()
	}
	end := l.start.Add(time.Minute)
	if l.counts == nil || !now.Before(end) {
		l.start, end, l.counts = now, now.Add(time.Minute), map[string]int{}
	}
	added := 0
	for _, q := range quotas {
		count, seen := l.counts[q.key]
		if !seen {
			added++
		}
		if count >= q.limit || len(l.counts)+added > limiterKeys {
			w.Header().Set("Retry-After", strconv.Itoa(int(math.Ceil(end.Sub(now).Seconds()))))
			return &HTTPError{Status: http.StatusTooManyRequests, Message: "Too many requests. Try again shortly."}
		}
	}
	for _, q := range quotas {
		l.counts[q.key]++
	}
	return nil
}

// limitAddress is the client address that request limits count. It is the
// address sign-in reports, which honours TRUST_PROXY. One client usually holds
// a whole IPv6 /64, so an IPv6 address counts as its /64.
func limitAddress(r *http.Request, settings AuthSettings) string {
	address := authClientIP(r, settings)
	if ip := net.ParseIP(address); ip != nil && ip.To4() == nil {
		return ip.Mask(net.CIDRMask(64, 128)).String()
	}
	return address
}

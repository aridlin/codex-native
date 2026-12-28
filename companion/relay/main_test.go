package main

import (
	"bufio"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func dial(t *testing.T, server, side, channel, auth string, status int) *stream {
	t.Helper()
	c, err := net.DialTimeout("tcp", server, time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	c.SetDeadline(time.Now().Add(2 * time.Second))
	if auth != "" {
		auth = "Authorization: Bearer " + auth + "\r\n"
	}
	_, err = fmt.Fprintf(c, "GET %s HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: %s\r\nX-Side: %s\r\nX-Channel: %s\r\n%s\r\n", endpoint, protocol, side, channel, auth)
	if err != nil {
		t.Fatal(err)
	}
	in := bufio.NewReader(c)
	res, err := http.ReadResponse(in, nil)
	if err != nil {
		t.Fatal(err)
	}
	if res.StatusCode != status {
		t.Fatalf("expected %d, received %d", status, res.StatusCode)
	}
	return &stream{c, in}
}
func TestJoin(t *testing.T) {
	key := strings.Repeat("a", 64)
	name := strings.Repeat("b", 64)
	hub := newRelay(key)
	srv := httptest.NewServer(hub)
	defer srv.Close()
	address := srv.Listener.Addr().String()
	dial(t, address, "phone", name, "", 404)
	dial(t, address, "desktop", name, "", 401)
	pc := dial(t, address, "desktop", name, key, 101)
	dial(t, address, "desktop", name, key, 409)
	mobile := dial(t, address, "phone", name, "", 101)
	dial(t, address, "phone", name, "", 404)
	if b, err := pc.in.ReadByte(); err != nil || b != 1 {
		t.Fatal("missing peer")
	}
	for _, p := range [][2]*stream{{mobile, pc}, {pc, mobile}} {
		if _, err := p[0].Write([]byte("sample")); err != nil {
			t.Fatal(err)
		}
		part := make([]byte, 6)
		if _, err := io.ReadFull(p[1].in, part); err != nil || string(part) != "sample" {
			t.Fatal("invalid tunnel payload")
		}
	}
	mobile.Close()
	if _, err := pc.in.ReadByte(); err != io.EOF {
		t.Fatalf("shutdown: %v", err)
	}
}
func TestWaitExpires(t *testing.T) {
	hub := newRelay("demo")
	hub.wait = 40 * time.Millisecond
	srv := httptest.NewServer(hub)
	defer srv.Close()
	pc := dial(t, srv.Listener.Addr().String(), "desktop", strings.Repeat("e", 64), "demo", 101)
	if _, err := pc.in.ReadByte(); err != io.EOF {
		t.Fatalf("waiting: %v", err)
	}
}
func TestHostQuitBeforePair(t *testing.T) {
	hub := newRelay("demo")
	srv := httptest.NewServer(hub)
	defer srv.Close()
	pc := dial(t, srv.Listener.Addr().String(), "desktop", strings.Repeat("a", 64), "demo", 101)
	pc.Close()
	for i := 0; i < 50; i++ {
		time.Sleep(time.Millisecond * 10)
		hub.mu.Lock()
		left := len(hub.waiting)
		hub.mu.Unlock()
		if left == 0 {
			return
		}
	}
	t.Fatal("closed host still waiting")
}

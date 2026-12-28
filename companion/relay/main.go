// The relay joins one outbound desktop stream to one outbound phone stream.
// Terminate HTTPS at the reverse proxy. App messages require a second TLS
// handshake between the endpoints. This process has no application keys.
package main

import (
	"bufio"
	"crypto/subtle"
	"encoding/hex"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"strings"
	"sync"
	"time"
)

const endpoint = "/codex-native/v1/connect"
const protocol = "codex-pair-v1"
const maxStreams = 48

type stream struct {
	net.Conn
	in *bufio.Reader
}

type relay struct {
	hostAuth string
	slots    chan struct{}
	mu       sync.Mutex
	waiting  map[string]chan *stream
	wait     time.Duration
}

func newRelay(hostAuth string) *relay {
	return &relay{hostAuth: hostAuth, slots: make(chan struct{}, maxStreams), waiting: make(map[string]chan *stream), wait: 90 * time.Second}
}

func (r *relay) ServeHTTP(w http.ResponseWriter, req *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	if req.Method != "GET" || req.URL.Path != endpoint || req.URL.RawQuery != "" || req.ContentLength != 0 || req.ProtoMajor != 1 || !strings.EqualFold(req.Header.Get("Upgrade"), protocol) || !strings.EqualFold(req.Header.Get("Connection"), "upgrade") {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	name := req.Header.Get("X-Channel")
	if _, e := hex.DecodeString(name); e != nil || len(name) != 64 {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	host := req.Header.Get("X-Side") == "desktop"
	if host {
		if subtle.ConstantTimeCompare([]byte(req.Header.Get("Authorization")), []byte("Bearer "+r.hostAuth)) != 1 {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
	} else if req.Header.Get("X-Side") != "phone" || req.Header.Get("Authorization") != "" {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	select {
	case r.slots <- struct{}{}:
		defer func() { <-r.slots }()
	default:
		w.WriteHeader(http.StatusServiceUnavailable)
		return
	}
	r.mu.Lock()
	pair := r.waiting[name]
	if host {
		if pair != nil {
			r.mu.Unlock()
			w.WriteHeader(http.StatusConflict)
			return
		}
		pair = make(chan *stream)
		r.waiting[name] = pair
	} else {
		if pair == nil {
			r.mu.Unlock()
			w.WriteHeader(http.StatusNotFound)
			return
		}
		delete(r.waiting, name)
	}
	r.mu.Unlock()
	if host {
		defer func() {
			r.mu.Lock()
			if r.waiting[name] == pair {
				delete(r.waiting, name)
			}
			r.mu.Unlock()
		}()
	}
	h, ok := w.(http.Hijacker)
	if !ok {
		w.WriteHeader(http.StatusInternalServerError)
		return
	}
	conn, buf, err := h.Hijack()
	if err != nil {
		return
	}
	owns := true
	defer func() {
		if owns {
			conn.Close()
		}
	}()
	conn.SetDeadline(time.Now().Add(5 * time.Second))
	if _, err = buf.WriteString("HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: " + protocol + "\r\n\r\n"); err != nil || buf.Flush() != nil {
		return
	}
	peer := &stream{conn, buf.Reader}
	if !host {
		select {
		case pair <- peer:
			owns = false
		case <-time.After(5 * time.Second):
		}
		return
	}
	// Before pairing the desktop waits for our one-byte ready signal. Drop
	// closed hosts immediately so a reconnect can claim the same channel.
	disconnected := make(chan error, 1)
	conn.SetReadDeadline(time.Now().Add(r.wait))
	go func() { _, err := peer.in.Peek(1); disconnected <- err }()
	var phone *stream
	select {
	case phone = <-pair:
	case <-disconnected:
		return
	}
	defer phone.Close()
	conn.SetReadDeadline(time.Now())
	if e, ok := (<-disconnected).(net.Error); !ok || !e.Timeout() {
		return
	}
	// Both ends must exchange the pairing handshake once connected. The tunnel
	// has a finite lifetime even if one peer fails to shut down cleanly.
	deadline := time.Now().Add(6 * time.Hour)
	peer.SetDeadline(deadline)
	phone.SetDeadline(deadline)
	if _, err = peer.Write([]byte{1}); err != nil {
		return
	}
	done := make(chan struct{}, 2)
	pump := func(dst, src *stream) {
		_, _ = io.Copy(dst.Conn, src.in)
		done <- struct{}{}
	}
	go pump(peer, phone)
	go pump(phone, peer)
	<-done
	peer.Close()
	phone.Close()
	<-done
}

func main() {
	token := os.Getenv("CODEX_RELAY_HOST")
	if _, err := hex.DecodeString(token); len(token) != 64 || err != nil {
		log.Fatal("Missing relay host configuration")
	}
	server := http.Server{Addr: "127.0.0.1:39157", Handler: newRelay(token), MaxHeaderBytes: 4096, ReadHeaderTimeout: 5 * time.Second, IdleTimeout: 15 * time.Second, WriteTimeout: 8 * time.Second}
	log.Fatal(server.ListenAndServe())
}

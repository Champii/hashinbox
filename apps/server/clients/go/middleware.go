// Hand-written: sessions as HTTPClient middleware. A SessionStore holds
// the session SessionAuth sends:
// `client.Use(TOTP(store), SessionAuth(store), Renew(store))`; a fixed
// token is `client.Use(Token(t))`. The caller puts it there: a login's
// (ParseSession of SessionCreate's token), or one a key signs
// (secret.Issue).

package hashinbox

import (
	"context"
	"net/http"
	"sync"
)

// The headers the middleware read and send.
const (
	// HeaderSession is on an answer: the renewed session (a JWT) to send
	// from now.
	HeaderSession = "X-Session"
	// HeaderTOTP is on a request: the two-factor code the server asked for
	// (ReasonTOTPRequired).
	HeaderTOTP = "X-Totp"
)

// SessionStore is the session the middleware send and drop; its zero
// value holds none. Safe for concurrent use.
type SessionStore struct {
	// OnSession, if set, is called with each new session, and nil once it
	// is dropped (a 401 for it).
	OnSession func(session *Session)
	// TOTP, if set, asks for the two-factor code a 401 totp_required wants
	// (err that 401, or the wrong_credentials a wrong code got); false:
	// cancelled, the 401 stands. Without it, that 401 stands.
	TOTP func(ctx context.Context, sent *Sent, err *APIError) (code string, ok bool)

	mu      sync.Mutex
	session *Session
}

// Session is the session sent; false when none.
func (s *SessionStore) Session() (Session, bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.session == nil {
		return Session{}, false
	}
	return *s.session, true
}

// SetSession sends session from now (nil: none), and calls OnSession.
func (s *SessionStore) SetSession(session *Session) {
	if session != nil {
		copied := *session
		session = &copied
	}
	s.mu.Lock()
	s.session = session
	s.mu.Unlock()
	if s.OnSession != nil {
		s.OnSession(session)
	}
}

// Token sends `Authorization: Bearer token`: a fixed token, nothing else.
func Token(token string) Middleware {
	return Middleware{Before: func(_ context.Context, sent *Sent) error {
		sent.Header.Set("Authorization", "Bearer "+token)
		return nil
	}}
}

// SessionAuth sends the store's session as `Authorization: Bearer …` (none
// for a login, SessionCreate); a 401 for it drops it, but one about a
// two-factor code (totp_required, or any 401 to a request that sent
// X-Totp: TOTP's).
func SessionAuth(store *SessionStore) Middleware {
	return Middleware{
		Before: func(_ context.Context, sent *Sent) error {
			if sent.Operation.ID == sessionCreate.ID {
				return nil
			}
			if current, ok := store.Session(); ok {
				sent.Header.Set("Authorization", "Bearer "+current.Token)
			}
			return nil
		},
		After: func(_ context.Context, sent *Sent, response *http.Response, _ Retry) (*http.Response, error) {
			if response.StatusCode != http.StatusUnauthorized || sent.Header.Get("Authorization") == "" {
				return nil, nil
			}
			if sent.Header.Get(HeaderTOTP) != "" || ErrorFromResponse(response).Reason == ReasonTOTPRequired {
				return nil, nil
			}
			store.SetSession(nil)
			return nil, nil
		},
	}
}

// TOTP makes a 401 totp_required (or wrong_credentials for a sent X-Totp)
// ask store.TOTP for the code and retry with X-Totp; cancelled, the 401
// stands. Use it before SessionAuth, so SessionAuth sees the retried
// answer.
func TOTP(store *SessionStore) Middleware {
	return Middleware{After: func(ctx context.Context, sent *Sent, response *http.Response, retry Retry) (*http.Response, error) {
		if response.StatusCode != http.StatusUnauthorized || store.TOTP == nil {
			return nil, nil
		}
		err := ErrorFromResponse(response)
		asks := ReasonTOTPRequired
		if sent.Header.Get(HeaderTOTP) != "" {
			asks = ReasonWrongCredentials
		}
		if err.Reason != asks {
			return nil, nil
		}
		code, ok := store.TOTP(ctx, sent, err)
		if !ok {
			return nil, nil
		}
		sent.Header.Set(HeaderTOTP, code)
		return retry(ctx, sent)
	}}
}

// Renew makes an answer's X-Session (a renewed session) the store's
// session.
func Renew(store *SessionStore) Middleware {
	return Middleware{After: func(_ context.Context, _ *Sent, response *http.Response, _ Retry) (*http.Response, error) {
		renewed := response.Header.Get(HeaderSession)
		if renewed == "" {
			return nil, nil
		}
		session, err := ParseSession(renewed)
		if err != nil {
			return nil, err
		}
		store.SetSession(&session)
		return nil, nil
	}}
}

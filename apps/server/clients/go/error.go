// Hand-written: APIError, the API's error, what every failure becomes:
// read from an answer (ErrorFromResponse) or wrapped (WrapError).

package hashinbox

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
)

// The reasons an error answers with: what a client acts on, as
// APIError.Reason.
const (
	ReasonWrongCredentials = "wrong_credentials"
	ReasonTOTPRequired     = "totp_required"
	ReasonSessionExpired   = "session_expired"
	ReasonMissingScope     = "missing_scope"
)

// APIError is any failure as the API's error: its kind, message, reason,
// details, and the answer's status (0 when none came). A plain value;
// ErrorFromResponse reads one from an answer, WrapError turns any error
// into one.
type APIError struct {
	Status  int
	Kind    Kind
	Message string
	Reason  string
	// Details are the fields that failed their check, and the reason's
	// metadata: {"scope": "…"}; "response": an answer's body that did not
	// parse, its first 1024 characters.
	Details Details
	Cause   error
}

// ErrorFromResponse is the error of a non-2xx response, its body read
// (and put back, to be read again): in the API's error shape that error,
// with its status; any other body (an HTML 502 from a proxy, an empty
// body, other JSON, as health_get's 503 Report) the kind of its status,
// its text's first 1024 characters as Details.Metadata["response"].
func ErrorFromResponse(response *http.Response) *APIError {
	var raw []byte
	if response.Body != nil {
		var err error
		raw, err = io.ReadAll(response.Body)
		response.Body.Close()
		if err != nil {
			return WrapError(err, transportKind(err))
		}
	}
	response.Body = io.NopCloser(bytes.NewReader(raw))
	return errorOf(response.StatusCode, raw)
}

// WrapError is err as an *APIError, nil for nil: the *APIError it wraps,
// as is; else kind, its message, err as Cause.
func WrapError(err error, kind Kind) *APIError {
	if err == nil {
		return nil
	}
	var api *APIError
	if errors.As(err, &api) {
		return api
	}
	return &APIError{Kind: kind, Message: err.Error(), Cause: err}
}

// transportKind is the kind of what sending failed with: a cancel, a
// timeout, else a network error.
func transportKind(err error) Kind {
	var timeout interface{ Timeout() bool }
	switch {
	case errors.Is(err, context.Canceled):
		return KindCancelled
	case errors.Is(err, context.DeadlineExceeded), errors.As(err, &timeout) && timeout.Timeout():
		return KindDeadlineExceeded
	}
	return KindUnavailable
}

// statusKind is the kind of a status whose body is not the API's error:
// other 5xx unavailable, other 4xx invalid_argument.
func statusKind(status int) Kind {
	switch status {
	case 400:
		return KindInvalidArgument
	case 401:
		return KindUnauthenticated
	case 403:
		return KindPermissionDenied
	case 404:
		return KindNotFound
	case 409:
		return KindAlreadyExists
	case 422:
		return KindFailedPrecondition
	case 429:
		return KindResourceExhausted
	case 499:
		return KindCancelled
	case 501:
		return KindUnimplemented
	case 503:
		return KindUnavailable
	case 504:
		return KindDeadlineExceeded
	}
	if status >= 500 {
		return KindUnavailable
	}
	if status >= 400 {
		return KindInvalidArgument
	}
	return KindUnknown
}

// errorOf is the error of an answer of status and body raw: its body's,
// else its status's kind with the body kept. Every field of details must
// hold both its field and message.
func errorOf(status int, raw []byte) *APIError {
	var body struct {
		Kind    Kind    `json:"kind"`
		Message *string `json:"message"`
		Reason  *string `json:"reason"`
		Details *struct {
			Fields []struct {
				Field   *string `json:"field"`
				Message *string `json:"message"`
			} `json:"fields"`
			Metadata map[string]string `json:"metadata"`
		} `json:"details"`
	}
	unparsed := func() *APIError {
		text := []rune(string(raw))
		return &APIError{
			Status:  status,
			Kind:    statusKind(status),
			Message: fmt.Sprintf("could not parse the response (HTTP %d)", status),
			Details: Details{Metadata: map[string]string{"response": string(text[:min(len(text), 1024)])}},
		}
	}
	if json.Unmarshal(raw, &body) != nil || !body.Kind.known() || body.Message == nil {
		return unparsed()
	}
	e := &APIError{Status: status, Kind: body.Kind, Message: *body.Message}
	if body.Reason != nil {
		e.Reason = *body.Reason
	}
	if body.Details == nil {
		return e
	}
	e.Details.Metadata = body.Details.Metadata
	for _, f := range body.Details.Fields {
		if f.Field == nil || f.Message == nil {
			return unparsed()
		}
		e.Details.Fields = append(e.Details.Fields, Field{Field: *f.Field, Message: *f.Message})
	}
	return e
}

// Unwrap is its Cause.
func (e *APIError) Unwrap() error {
	return e.Cause
}

// Error is its status, kind, reason and message.
func (e *APIError) Error() string {
	text := fmt.Sprintf("hashinbox: HTTP %d", e.Status)
	if e.Kind != "" {
		text += " " + string(e.Kind)
	}
	if e.Reason != "" {
		text += " (" + e.Reason + ")"
	}
	if e.Message != "" {
		text += ": " + e.Message
	}
	return text
}

// known reports whether k is a Kind the API answers with.
func (k Kind) known() bool {
	switch k {
	case KindCancelled, KindUnknown, KindInvalidArgument, KindDeadlineExceeded, KindNotFound, KindAlreadyExists,
		KindPermissionDenied, KindResourceExhausted, KindFailedPrecondition, KindAborted, KindOutOfRange,
		KindUnimplemented, KindInternal, KindUnavailable, KindDataLoss, KindUnauthenticated:
		return true
	}
	return false
}

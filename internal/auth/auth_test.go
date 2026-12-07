package auth

import "testing"

func TestPasswordRoundTrip(t *testing.T) {
	params := Params{Memory: 8 * 1024, Iterations: 1, Parallelism: 1, SaltLength: 16, KeyLength: 32}
	hash, err := HashPassword("correct horse battery staple", params)
	if err != nil {
		t.Fatal(err)
	}
	if !VerifyPassword("correct horse battery staple", hash) {
		t.Fatal("password should verify")
	}
	if VerifyPassword("wrong password", hash) {
		t.Fatal("wrong password must not verify")
	}
}

func TestTokenStrengthAndHash(t *testing.T) {
	token, err := RandomToken(32)
	if err != nil {
		t.Fatal(err)
	}
	if len(token) < 32 {
		t.Fatalf("token too short: %d", len(token))
	}
	hash := HashToken(token)
	if len(hash) != 64 {
		t.Fatalf("unexpected hash length: %d", len(hash))
	}
	if !SameTokenHash(hash, HashToken(token)) {
		t.Fatal("same token hash mismatch")
	}
}

func TestPasswordPolicy(t *testing.T) {
	params := DefaultParams()
	if _, err := HashPassword("short", params); err == nil {
		t.Fatal("short password should be rejected")
	}
}

-- Long-lived API tokens for non-interactive clients. Only the SHA-256 hex
-- digest of the token is stored; the plaintext is revealed once at mint.
CREATE TABLE api_tokens (
    id UUID PRIMARY KEY,
    token_hash VARCHAR(64) NOT NULL UNIQUE,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    label VARCHAR(255),
    created_at TIMESTAMP NOT NULL,
    expires_at TIMESTAMP NOT NULL,
    last_used_at TIMESTAMP,
    revoked_at TIMESTAMP
);

CREATE INDEX idx_api_tokens_user_id ON api_tokens (user_id);

-- Auth and RBAC (phase 3): users, sessions, virtual API keys, and
-- spatie-style roles/permissions assigned to users or keys.

CREATE TABLE users (
    id             bigserial PRIMARY KEY,
    username       text NOT NULL UNIQUE,
    password_hash  text NOT NULL,
    is_active      boolean NOT NULL DEFAULT true,
    created_at     timestamptz NOT NULL DEFAULT now(),
    last_login_at  timestamptz
);

CREATE TABLE api_keys (
    id            bigserial PRIMARY KEY,
    user_id       bigint NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name          text NOT NULL,
    prefix        text NOT NULL,
    key_hash      text NOT NULL UNIQUE,
    created_at    timestamptz NOT NULL DEFAULT now(),
    last_used_at  timestamptz,
    expires_at    timestamptz,
    revoked_at    timestamptz
);
CREATE INDEX api_keys_user_id ON api_keys (user_id);

CREATE TABLE sessions (
    id            bigserial PRIMARY KEY,
    user_id       bigint NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    token_hash    text NOT NULL UNIQUE,
    created_at    timestamptz NOT NULL DEFAULT now(),
    expires_at    timestamptz NOT NULL,
    last_seen_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX sessions_user_id ON sessions (user_id);

CREATE TABLE roles (
    id    bigserial PRIMARY KEY,
    name  text NOT NULL UNIQUE
);

CREATE TABLE permissions (
    id    bigserial PRIMARY KEY,
    name  text NOT NULL UNIQUE
);

CREATE TABLE role_has_permissions (
    role_id        bigint NOT NULL REFERENCES roles (id) ON DELETE CASCADE,
    permission_id  bigint NOT NULL REFERENCES permissions (id) ON DELETE CASCADE,
    PRIMARY KEY (role_id, permission_id)
);

-- model_type/model_id name the subject: a user or an API key.
CREATE TABLE model_has_roles (
    role_id     bigint NOT NULL REFERENCES roles (id) ON DELETE CASCADE,
    model_type  text NOT NULL CHECK (model_type IN ('user', 'api_key')),
    model_id    bigint NOT NULL,
    PRIMARY KEY (role_id, model_type, model_id)
);
CREATE INDEX model_has_roles_subject ON model_has_roles (model_type, model_id);

CREATE TABLE model_has_permissions (
    permission_id  bigint NOT NULL REFERENCES permissions (id) ON DELETE CASCADE,
    model_type     text NOT NULL CHECK (model_type IN ('user', 'api_key')),
    model_id       bigint NOT NULL,
    PRIMARY KEY (permission_id, model_type, model_id)
);
CREATE INDEX model_has_permissions_subject ON model_has_permissions (model_type, model_id);

INSERT INTO permissions (name) VALUES
    ('llm.invoke:*'),
    ('usage.ingest'),
    ('usage.read'),
    ('usage.read_all'),
    ('credentials.read'),
    ('credentials.write'),
    ('models.read'),
    ('models.write'),
    ('settings.write'),
    ('keys.manage'),
    ('users.manage');

INSERT INTO roles (name) VALUES ('admin');
INSERT INTO role_has_permissions (role_id, permission_id)
SELECT r.id, p.id FROM roles r CROSS JOIN permissions p WHERE r.name = 'admin';

ALTER TABLE requests
    ADD CONSTRAINT requests_user_id_fkey
        FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE SET NULL,
    ADD CONSTRAINT requests_api_key_id_fkey
        FOREIGN KEY (api_key_id) REFERENCES api_keys (id) ON DELETE SET NULL;
CREATE INDEX requests_user_started ON requests (user_id, started_at);
CREATE INDEX requests_api_key_started ON requests (api_key_id, started_at);

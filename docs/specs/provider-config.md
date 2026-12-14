# Config — credentials & models (Spec & Cài đặt)

> **Source of truth** cho cấu hình upstream của proxy `cli-router`.
> Mọi thay đổi về field cấu hình credential/model phải đồng bộ với tài liệu này.
> (Tên file giữ nguyên `provider-config.md` để các link cũ không gãy.)
>
> Code tham chiếu: `crates/proxy/src/config.rs` (kiểu dữ liệu),
> `crates/proxy-admin-api/src/lib.rs` (payload wire của Admin API),
> `crates/proxy/src/adapters/providers/builder.rs` (wiring),
> `crates/proxy/src/adapters/providers/routing.rs` (resolve model → target),
> `crates/proxy/src/adapters/providers/*.rs` (default URL + xử lý auth từng kind).
> Thiết kế: `docs/superpowers/specs/2026-12-13-model-list-split-design.md`.

Config được lưu trong **SQLite** (`~/.local/share/cli-router/proxy.db`) — single source of
truth duy nhất, serialize dạng **JSON** qua serde. **Không có file config nào để sửa tay.**
Toàn bộ cấu hình được đọc/ghi qua **Admin API**, **web UI** (`/ui`) hoặc **TUI**
(`cargo run -p proxy-tui`), và có hiệu lực ngay (hot reload).

Config gồm **hai danh sách**, giống `model_list` của LiteLLM:

- **`credentials[]`** — *bạn là ai*: một tài khoản/key (kind, auth, URL, mode, giới hạn đồng thời, quirk của upstream).
- **`models[]`** — *model nào đi đâu*: một tên model client có thể gọi, được phục vụ bởi danh sách
  `targets` có thứ tự; mỗi target có thinking level và wire format riêng.

Các ví dụ dưới đây là **payload JSON** đúng shape mà `PUT /admin/config` nhận (kiểu
`ConfigPayload`) hoặc là phần tử của từng mảng. Cách áp dụng nhanh:

```bash
curl -X PUT http://127.0.0.1:8787/admin/config \
  -H "content-type: application/json" \
  -d @config.json
```

> **Cảnh báo:** `PUT /admin/config` thay **cả** config. Payload thiếu `models` hoặc `router` sẽ
> đặt chúng về rỗng/mặc định (xóa sạch model list). Để sửa một phần, dùng endpoint theo section:
> `PUT /admin/models`, `PUT /admin/quota`, `PUT /admin/settings`, `POST|PUT|DELETE /admin/credentials*`.

---

## 1. Cấu trúc tổng thể (`ConfigPayload`)

```jsonc
{
  "port": 8787,                 // cổng proxy, default 8787
  "credentials": [ /* CredentialPayload — §2 */ ],
  "models":      [ /* ModelEntryPayload — §9 */ ],
  "quota":       [ /* QuotaPayload */ ],   // `provider` của rule = tên credential
  "affinity":    { "enabled": true, "headers": ["x-session-id", "anthropic-session-id"] },
  "router":      { "num_retries": 0, "request_timeout_secs": null }, // retry/timeout (§10)
  "proxy_db":    null,          // optional override đường dẫn DB
  "pricing_db":  null           // optional override đường dẫn pricing DB
}
```

Ví dụ tối thiểu (một tài khoản Z.ai, phục vụ mọi model `glm-*`):

```jsonc
{
  "port": 8787,
  "credentials": [
    { "name": "zai", "kind": "zai", "auth": { "type": "api_key", "value": "<zai-api-key>" } }
  ],
  "models": [
    { "name": "glm-*", "targets": [ { "credential": "zai", "model": "*" } ] }
  ]
}
```

Ràng buộc validate (`Config::validate` → `validate_model_list`):

- Phải có **ít nhất 1 credential**; `name` của credential **duy nhất**.
- Tên model không rỗng, không có khoảng trắng, **duy nhất**; nếu có `* ? [ {` thì phải là glob hợp lệ.
- Mỗi model có **≥1 target**; mỗi target có `model` không rỗng và `credential` trỏ tới credential
  **tồn tại**, ở mode `enabled` hoặc `monitor` (xem §5e). Target trỏ tới credential `disabled` bị **từ chối lúc lưu**.
- `thinking_level` của target phải nằm trong danh sách mà `kind` của credential hỗ trợ (§5c).
- `router.num_retries` 0–5; `router.request_timeout_secs` 1–3600 hoặc `null`.
- **Không xóa/đổi tên** được credential còn được target của model hoặc quota rule nhắc tới: admin API
  trả **409 Conflict** kèm danh sách nơi đang dùng. Tạo trùng tên, hoặc đổi tên sang tên đã có, cũng là 409.

---

## 2. `CredentialPayload` — ý nghĩa từng field

| Field | Kiểu | Bắt buộc | Default | Áp dụng cho kind | Ý nghĩa |
|-------|------|:---:|---------|------------------|---------|
| `name` | `string` | ✅ | — | mọi kind | Định danh duy nhất. Dùng trong `targets[].credential`, quota rule và namespace (`<name>/<model>`). Được ghi vào cột `requests.provider` của log. |
| `kind` | `string` | ✅ | — | — | Loại upstream, quyết định endpoint mặc định + cách xử lý format/auth. Xem §3. |
| `mode` | `string?` | ❌ | `"enabled"` | mọi kind | `enabled`, `monitor`, `disabled`. Xem §5e. |
| `enabled` | `bool?` | ❌ | `true` | mọi kind | **Legacy.** Chỉ được đọc khi `mode` vắng mặt. Daemon luôn ghi ra `mode != disabled`. |
| `auth` | `AuthPayload` | ❌ | `{"type":"passthrough"}` | mọi kind | Cách proxy xác thực **tới** upstream. Xem §4. |
| `anthropic_base_url` | `string?` | ❌ | theo kind | kind có endpoint Anthropic | Ghi đè endpoint **Anthropic-compatible**. |
| `openai_base_url` | `string?` | ❌ | theo kind | kind có endpoint OpenAI | Ghi đè endpoint **OpenAI-compatible**. Với `deepseek`/`openai`/`codex` (OpenAI-only) đây là endpoint duy nhất. |
| `format_mode` | `string?` | ❌ | `"both"` | mọi kind trừ `codex` | Quirk của credential: endpoint nào proxy được phép dùng (`both` / `anthropic` / `openai`). Xem §5b. |
| `thinking_mode` | `string?` | ❌ | `"split_only"` | `minimax` | Quirk: cách xử lý nội dung thinking/reasoning trong response. Xem §5. |
| `sanitize_empty_tools` | `bool?` | ❌ | `false` | `kimi` | Quirk: bỏ các tool call `bash` rỗng khỏi response Anthropic. |
| `max_concurrent` | `number?` | ❌ | `null` (default của pool = 64) | mọi kind | Số request đồng thời tối đa qua credential này — **một semaphore dùng chung** cho mọi target nhắc tới nó. |

> **`thinking_level`, `thinking_force` và wire `format` không còn là field của credential.** Chúng nằm trên
> **target** của model (§5c, §5d). `thinking_mode`, `sanitize_empty_tools`, `format_mode` ở lại credential vì
> là đặc tính wire của upstream, không phải lựa chọn theo model.

---

## 3. `kind` — endpoint mặc định & format

> Các URL mặc định dưới đây là giá trị **prefill** (web UI/TUI lấy từ `GET /admin/credential-kinds`). Credential
> đã lưu phải có ít nhất một trong `anthropic_base_url` / `openai_base_url`; daemon không tự điền khi thiếu.

`kind` chấp nhận (không phân biệt hoa thường) các alias sau:

| `kind` value | Alias được chấp nhận | Format hỗ trợ | `anthropic_base_url` default | `openai_base_url` default |
|---|---|---|---|---|
| `anthropic` | — | Anthropic | `https://api.anthropic.com` | — |
| `zai` | `z.ai`, `z-ai` | Anthropic + OpenAI | `https://api.z.ai/api/anthropic` | `https://api.z.ai/api/paas/v4` |
| `deepseek` | `deep-seek` | **OpenAI-only** | — | `https://api.deepseek.com/v1` |
| `openai` | `open_ai` | **OpenAI-only** | — | `https://api.openai.com/v1` |
| `codex` | — | OpenAI (Responses API) | — | `https://chatgpt.com/backend-api/codex` |
| `minimax` | — | Anthropic + OpenAI | `https://api.minimaxi.com/anthropic` | `https://api.minimaxi.com/v1` |
| `kimi` | `moonshot` | Anthropic + OpenAI | `https://api.moonshot.ai/anthropic` | `https://api.moonshot.ai/v1` |
| `opencode_go` | `opencode-go` | Anthropic + OpenAI + Responses (theo model, xem §5d và §6.8) | `https://opencode.ai/zen/go` | `https://opencode.ai/zen/go/v1` |
| `muse` | — | Anthropic + OpenAI | `https://api.meta.ai` | `https://api.meta.ai/v1` |

**Format nào đi qua endpoint nào:**
- Request Anthropic (`POST /v1/messages`) → đi qua `anthropic_base_url` của credential.
- Request OpenAI (`POST /v1/chat/completions`) → đi qua `openai_base_url`.
- Nếu client gửi format mà credential không hiểu, proxy dịch chéo (Anthropic↔OpenAI) khi có thể; kind OpenAI-only sẽ lỗi nếu gọi `/v1/messages` mà không dịch được.
- **Ngoại lệ `opencode_go`:** wire format được chọn theo **model**, qua `format` trên target (§5d), không theo endpoint client gọi. Proxy vẫn dịch chéo như bình thường khi format client dùng khác với format model đó yêu cầu.

## 4. `auth` (`AuthPayload`) — cách xác thực tới upstream

`auth` là object tagged bằng field `type`. Secrets luôn bị redact trong log.

| `type` | Field kèm theo | Áp dụng | Hành vi |
|--------|-------|---------|---------|
| `passthrough` (default) | — | mọi kind | Chuyển tiếp nguyên `x-api-key` / `Authorization` client gửi. |
| `api_key` | `value` | mọi kind | Chèn `x-api-key: <value>`. Với endpoint OpenAI-format của `zai`/`minimax`/`kimi`/`deepseek`, tự convert sang `Authorization: Bearer <value>`. |
| `bearer` | `value` | mọi kind | Chèn `Authorization: Bearer <value>`. |
| `anthropic_oauth` | `access_token`, `refresh_token`, `expires_at_ms` | `anthropic` | Session OAuth Anthropic. Proxy tự refresh trước khi hết hạn và retry 1 lần khi gặp 401. |
| `openai_oauth` | `access_token`, `refresh_token`, `expires_at_ms` | `openai`, `codex` | Session OAuth OpenAI. Cùng cơ chế refresh như trên. |
| `codex_auto` | — | `codex`, `openai` | Đọc token từ `~/.codex/auth.json` (cache Codex CLI) lúc khởi động và mỗi lần refresh nền. **Không** lưu token trong DB. |

Ví dụ các dạng `auth`:

```jsonc
{ "type": "passthrough" }
{ "type": "api_key", "value": "sk-ant-..." }
{ "type": "bearer",  "value": "sk-ant-oat-..." }
{ "type": "anthropic_oauth", "access_token": "...", "refresh_token": "...", "expires_at_ms": 1746300000000 }
{ "type": "openai_oauth",    "access_token": "...", "refresh_token": "...", "expires_at_ms": 1746300000000 }
{ "type": "codex_auto" }
```

- `value` được lưu và gửi **nguyên văn**. **Không** có nội suy biến môi trường kiểu `${VAR}` — nếu ghi `"value": "${MOONSHOT_API_KEY}"` thì proxy gửi đúng chuỗi literal `${MOONSHOT_API_KEY}` lên upstream và bị **401**. Dán key thật vào `value`.
- `expires_at_ms` là Unix epoch **millisecond**. Background task refresh khi còn trong vòng 5 phút trước hạn.
- OAuth thường được thiết lập qua web UI hoặc TUI (mục §7), không nhập tay.

---
## 5. `thinking_mode` (chỉ `minimax`, trên credential)

MiniMax (M2.x, M3) sinh nội dung thinking/reasoning. Proxy tự chèn `reasoning_split: true` vào
request để MiniMax tách phần thinking, rồi xử lý theo `thinking_mode`:

| Value | Hành vi |
|-------|---------|
| `split_only` (default) | Bỏ các tag thinking nội bộ trong `content`, **giữ** `reasoning_content` và `reasoning_details` để client hiển thị. |
| `strip_all` | Bỏ **toàn bộ** thinking: tag, `reasoning_content`, `reasoning_details`. |

---
## 5b. `format_mode` — ghim endpoint của credential

Mặc định `both`: request đi thẳng qua endpoint khớp format của client, không dịch.
`format_mode` là quirk của **credential** (áp cho mọi model đi qua nó). Muốn ghim format cho **một model**, dùng `format` trên target (§5d).
Đặt `anthropic` hoặc `openai` khi một trong hai endpoint của upstream bị lỗi và
bạn muốn mọi client đi qua endpoint còn lại (proxy tự dịch chiều còn thiếu).

| Value | Hành vi |
|---|---|
| `both` (default) | Client Anthropic → endpoint Anthropic; client OpenAI → endpoint OpenAI. Chỉ dịch khi credential không phục vụ format của client. |
| `anthropic` | Mọi request đi endpoint Anthropic; client OpenAI được dịch `openai→anthropic`. |
| `openai` | Mọi request đi endpoint OpenAI; client Anthropic được dịch `anthropic→openai`. |

Nếu format được ghim không có URL tương ứng, giá trị bị bỏ qua và credential vẫn
quảng bá các endpoint đã cấu hình — cấu hình sai không làm chết credential.

**Ca dùng thực tế — MiniMax:** endpoint OpenAI của MiniMax tách thinking khỏi câu
trả lời theo thẻ `</think>`, nhưng model thường xuyên phát các ký tự đầu của câu
trả lời *trước* thẻ đó. Phần đó rơi vào `reasoning_content` và client không bao
giờ thấy — biểu hiện là câu trả lời bị mất phần đầu. Endpoint Anthropic tách
đúng, nên đặt `format_mode: "anthropic"` cho credential `minimax` nếu bạn dùng client nói
OpenAI (opencode).

---
## 5c. `thinking_level` / `thinking_force` — mức suy nghĩ, theo từng target

Mỗi kind có một khoang wire khác nhau để điều khiển mức suy nghĩ (`output_config.effort`,
`reasoning.effort`, `reasoning_effort`, hoặc `thinking.type` tùy provider). `thinking_level`
(trên **target** của model, không phải credential) là một field chung duy nhất trừu tượng hóa tất cả các khoang đó: proxy tự dịch giá trị đã
chọn sang đúng shape JSON của kind, merge vào body gửi đi (theo RFC 7396 JSON Merge Patch)
sau khi `format_mode`/`format` của target/dịch định dạng đã quyết định request thực sự đi format nào.

`unset` (default) nghĩa là proxy không chèn gì cả — upstream dùng mặc định của chính nó.
Mỗi kind chỉ cho chọn trong danh sách mức mà upstream của nó thực sự hỗ trợ; lưu target với mức ngoài danh sách của `kind` credential bị
validate **từ chối** (`GET /admin/credential-kinds` trả `thinking_levels`; web UI chỉ hiện các mức đó):

| kind | Các mức được hỗ trợ |
|---|---|
| `anthropic` | `off` · `low` · `medium` · `high` · `xhigh` · `max` |
| `codex` | `off` · `minimal` · `low` · `medium` · `high` · `xhigh` |
| `openai` | `off` · `minimal` · `low` · `medium` · `high` · `xhigh` |
| `zai` | `off` · `high` · `max` |
| `deepseek` | `high` · `max` |
| `kimi` | `low` · `high` · `max` |
| `minimax` | `off` · `adaptive` |

`thinking_force` (cũng trên target) quyết định mức này ghi đè hay chỉ điền khuyết:

- **`false`** (default) — proxy chỉ chèn mức đã cấu hình vào các key mà request của client
  **chưa** có sẵn. Client vẫn kiểm soát được theo từng request.
- **`true`** — patch merge đè lên bất kể client gửi gì, mức cấu hình luôn thắng.

Lưu ý theo từng kind:

- **DeepSeek** chấp nhận `low`/`medium` ở tầng wire nhưng upstream tự map cả hai về `high`,
  nên hai mức đó không được liệt kê trong danh sách chọn của `deepseek` — chọn thẳng `high`
  hoặc `max`.
- **MiniMax M2.x** bỏ qua `off`: model vẫn giữ reasoning bật dù `thinking.type` được đặt
  `disabled`. Chỉ M3 tôn trọng giá trị này.
- **Kimi K2.x** trả lỗi nếu request mang **cả** `thinking` lẫn `reasoning_effort` cùng lúc —
  tránh cấu hình chồng lấn thủ công từ phía client khi target đã có `thinking_level`.

---
## 5d. `format` trên target — ghim wire format theo từng model

Thay cho `model_formats` cũ (chuỗi nén `glob=format` trên provider; đã bị xóa). Giờ mỗi **target** của
model có field `format` tùy chọn:

| `format` | Hành vi |
|---|---|
| vắng / `null` (default) | Do URL của credential và `format_mode` quyết định (§3, §5b) — không phụ thuộc model. |
| `anthropic` | Model này luôn đi endpoint Anthropic của credential. |
| `openai` | Model này luôn đi endpoint OpenAI (Chat Completions). |
| `responses` | Model này đi endpoint OpenAI **Responses** (`/responses`) của credential. |

- Không có alias `open_ai` cho field này (khác với `kind` ở §3).
- `format` **chỉ thu hẹp trong phạm vi credential thật sự phục vụ** (URL đã cấu hình, sau khi `format_mode`
  đã thu hẹp). Format không có endpoint tương ứng bị bỏ qua cho target đó và proxy rơi về capability sẵn có —
  cấu hình sai không làm model "biến mất", và `format` không thể lách qua `format_mode`.
- Vì `format` nằm trên target, *một* credential có thể phục vụ model A qua Anthropic và model B qua
  Responses bằng hai model entry riêng (ví dụ OpenCode Go, §6.8).
- Gợi ý có sẵn: `GET /admin/credential-kinds` trả `suggested_models` (hiện chỉ `opencode_go`); trang Models
  của web UI dùng chúng cho nút **Add from template**. Đây chỉ là mẫu — model list đã lưu mới quyết định routing.

**Cảnh báo khi tự đặt `responses`:** target `format: "responses"` trên credential `minimax`, `deepseek` hay
`openai` âm thầm bỏ qua các quirk theo kind đó (`reasoning_split`, `strip_tool_choice`) và mọi phép chèn
`thinking_level` — đường Responses không áp dụng quirk hay chèn thinking nào cả. Chỉ OpenCode Go (và Codex)
được thiết kế cho đường này.

---

## 5e. `mode` — mức tham gia của credential

| `mode` | Nhận request | Poll account usage | Dùng khi |
|---|:---:|:---:|---|
| `enabled` (default) | ✅ | ✅ | Bình thường. |
| `monitor` | ❌ | ✅ | Bạn muốn tiếp tục theo dõi số dư / quota của một subscription đang **park**, mà không tiêu credential của nó. |
| `disabled` | ❌ | ❌ | Tắt hẳn, giữ lại entry trong config. |

Điều quan trọng về `monitor`:

- **Không cần sửa `models` khi park.** Target vẫn được phép trỏ tới credential `monitor` (validate chấp nhận).
  Lúc dựng router, target đó bị **loại khỏi chuỗi của model** (kèm `warn!`): nếu nó là target đầu thì target
  kế được đôn lên; nếu *mọi* target của một model đều `monitor` thì model entry đó bị bỏ qua và request
  **rơi xuống** entry khớp tiếp theo (wildcard theo thứ tự list) thay vì lỗi.
- **Không còn entry nào phủ** thì client nhận `400 no model entry matches model '…'`, không phải lỗi cấu hình —
  hãy chắc chắn còn entry khác (vd `*`) phủ model đó.
- **Namespace override cũng không tới được:** `parked/claude-...` trả lỗi `unknown provider namespace`, vì
  credential `monitor` không nằm trong bảng leaf.
- Target trỏ tới credential `disabled` vẫn **bị từ chối lúc lưu** — muốn tắt hẳn thì gỡ target khỏi model
  trước (hoặc dùng `monitor`). Tên credential **không tồn tại** trong target cũng bị từ chối.

Trong web UI (trang **Credentials**) `mode` chọn trong form Add/Edit. Trong `proxy-tui`: cột `Mode` hiển thị
trạng thái hiện tại; `mode` **chỉ sửa được trong modal Add/Edit** (xoay vòng `enabled → monitor → disabled`
bằng `←/→`). TUI **từ chối** đặt `disabled` khi một model còn nhắc tới credential (TUI không sửa được model) —
dùng web UI, hoặc đặt `monitor`.

**Tương thích:** field `enabled` cũ vẫn còn trên wire. Daemon ghi nó ra như giá trị dẫn xuất
(`mode != disabled`) và **chỉ đọc** nó khi payload không có `mode`.

---

## 6. Hướng dẫn cài đặt từng kind

Mỗi upstream tối thiểu cần một entry trong `credentials[]` **và** ít nhất một `models[]` entry có target trỏ
tới nó (nếu không, chỉ còn namespace `<credential>/<model>` — §9 — tới được credential đó). Các block dưới đây
là phần tử của mảng `credentials` / `models` trong payload `PUT /admin/config`. Target `"model": "*"` nghĩa là
**gửi nguyên tên model client yêu cầu** lên upstream (không phải chuỗi `*`).

### 6.1 Anthropic

```jsonc
// credentials[]
{
  "name": "anthropic",
  "kind": "anthropic",
  "auth": { "type": "api_key", "value": "sk-ant-..." }
}
// models[]
{
  "name": "claude-*",
  "targets": [
    { "credential": "anthropic", "model": "*", "thinking_level": "high" }
    //                                          ↑ tùy chọn: mức mặc định khi request không chỉ định — §5c
  ]
}
```

- Nhận cả `/v1/messages` và `/v1/chat/completions` (dịch chéo sang Anthropic).
- Auth: `api_key`, `bearer` (token `claude setup-token`), `anthropic_oauth` (auto-refresh), hoặc `passthrough`.

### 6.2 Z.ai (GLM)

```jsonc
// credentials[]
{
  "name": "zai",
  "kind": "zai",
  "auth": { "type": "api_key", "value": "<zai-api-key>" },
  "openai_base_url": "https://api.z.ai/api/paas/v4"   // PAYG (default)
}
// models[]
{ "name": "glm-*", "targets": [ { "credential": "zai", "model": "*" } ] }
```

**Coding Plan vs Pay-As-You-Go** — Z.ai định tuyến theo header auth:

| Header gửi lên | Ghi vào ledger |
|---|---|
| `Authorization: Bearer <token>` | Coding Plan |
| `x-api-key: <token>` | Pay-as-you-go |

Nếu dùng **GLM Coding Plan**, cần cả 2:
1. `auth.type = "bearer"` (không phải `api_key`).
2. `openai_base_url = "https://api.z.ai/api/coding/paas/v4"` — tiền tố `coding/` chọn ledger Coding Plan cho request OpenAI-format.

```jsonc
{
  "name": "zai",
  "kind": "zai",
  "auth": { "type": "bearer", "value": "<zai-coding-plan-token>" },
  "openai_base_url": "https://api.z.ai/api/coding/paas/v4"
}
```

Endpoint Anthropic mặc định (`.../api/anthropic`) đã trỏ Coding Plan khi auth Bearer — không cần override cho client dùng Anthropic-format.

### 6.3 DeepSeek

```jsonc
// credentials[]
{
  "name": "deepseek",
  "kind": "deepseek",
  "auth": { "type": "bearer", "value": "<deepseek-key>" },
  "openai_base_url": "https://api.deepseek.com/v1"
}
// models[]
{
  "name": "deepseek-*",
  "targets": [ { "credential": "deepseek", "model": "*", "thinking_level": "high" } ]
}
```

- **OpenAI-only**: chỉ nhận `/v1/chat/completions` (client Anthropic được dịch chéo).
- Nên dùng `bearer`. Dùng `api_key` chỉ khi nguồn key mặc định gửi `x-api-key` (proxy tự convert sang Bearer).

### 6.4 OpenAI

```jsonc
// credentials[]
{
  "name": "openai",
  "kind": "openai",
  "auth": { "type": "bearer", "value": "sk-..." },
  "openai_base_url": "https://api.openai.com/v1"
}
// models[]
{ "name": "gpt-*", "targets": [ { "credential": "openai", "model": "*" } ] }
```

- **OpenAI-only**, endpoint default `https://api.openai.com/v1`.
- Auth: `bearer`/`api_key`, hoặc `openai_oauth`/`codex_auto` (OAuth ChatGPT).

### 6.5 Codex

```jsonc
// credentials[]
{
  "name": "codex",
  "kind": "codex",
  "auth": { "type": "codex_auto" }   // đọc ~/.codex/auth.json
}
// models[]
{
  "name": "gpt-5-codex*",
  "targets": [ { "credential": "codex", "model": "*", "thinking_level": "high" } ]
}
```

- Endpoint Codex Responses API (`https://chatgpt.com/backend-api/codex`); proxy dịch OpenAI-format sang Responses.
- Auth ưu tiên `codex_auto` (không lưu token trong DB) hoặc `openai_oauth`.
- `thinking_level` của target được chèn vào body OpenAI-format trước khi dịch, rồi map sang `reasoning.effort` của Responses API.

### 6.6 MiniMax

```jsonc
// credentials[]
{
  "name": "minimax",
  "kind": "minimax",
  "auth": { "type": "api_key", "value": "<minimax-key>" },
  "thinking_mode": "split_only"        // hoặc "strip_all" — quirk của credential
}
// models[]
{ "name": "MiniMax-*", "targets": [ { "credential": "minimax", "model": "*" } ] }
```

- Dual-format: `/v1/messages` qua `https://api.minimaxi.com/anthropic`, `/v1/chat/completions` qua `https://api.minimaxi.com/v1`.
- Xem §5 về `thinking_mode`.

### 6.7 Kimi (Moonshot)

```jsonc
// credentials[]
{
  "name": "kimi",
  "kind": "kimi",                       // alias: "moonshot"
  "auth": { "type": "api_key", "value": "sk-..." }
}
// models[]
{ "name": "kimi-*", "targets": [ { "credential": "kimi", "model": "*" } ] }
```

- Dual-format: `/v1/messages` qua `https://api.moonshot.ai/anthropic`, `/v1/chat/completions` qua `https://api.moonshot.ai/v1`.
- `api_key` được tự convert sang `Bearer` cho endpoint OpenAI-format.
- `sanitize_empty_tools` (quirk của credential): bỏ các tool call `bash` rỗng khỏi response Anthropic.

### 6.8 OpenCode Go

```jsonc
// credentials[]
{
  "name": "opencode-go",
  "kind": "opencode_go",                // alias: "opencode-go"
  "auth": { "type": "api_key", "value": "<opencode-go-key>" }
}
// models[] — bản "Add from template" (suggested_models) + catch-all
{ "name": "minimax-*",    "targets": [ { "credential": "opencode-go", "model": "*", "format": "anthropic" } ] },
{ "name": "qwen3.*",      "targets": [ { "credential": "opencode-go", "model": "*", "format": "anthropic" } ] },
{ "name": "grok-4.5",     "targets": [ { "credential": "opencode-go", "model": "*", "format": "responses" } ] },
{ "name": "gpt-5.6-luna", "targets": [ { "credential": "opencode-go", "model": "*", "format": "responses" } ] },
{ "name": "*",            "targets": [ { "credential": "opencode-go", "model": "*" } ] }
```

[OpenCode Go](https://opencode.ai/docs/go/) là gói subscription $10/tháng phục vụ 19 model coding, nhưng
**wire format phụ thuộc model, không phụ thuộc endpoint client gọi** — khác với mọi kind khác ở §3. Một
credential `opencode_go` duy nhất phục vụ cả 19 model, và `format` trên target chọn endpoint cho từng model.

- `anthropic_base_url`: `https://opencode.ai/zen/go`, client path `/v1/messages` được nối vào.
- `openai_base_url`: `https://opencode.ai/zen/go/v1`, path dịch `/chat/completions` được nối vào. Endpoint
  `/responses` (OpenAI Responses API) dùng chung base này, nối `/responses`.
- Auth: preset là `api_key` — `forward` gửi `x-api-key` trên path Anthropic, `forward_openai` tự convert sang
  `Authorization: Bearer` trên path OpenAI. **Đây là giả định chưa được xác minh** với API thật; nếu
  `/v1/messages` từ chối `x-api-key`, đổi `auth.type` sang `"bearer"`.

**Ba nhóm endpoint** (theo `https://opencode.ai/docs/go/`):

| Endpoint | Model |
|---|---|
| `/chat/completions` (không cần `format` — xem caveat bên dưới) | `glm-5.1`, `glm-5.2`, `glm-5.3`, `kimi-k3`, `kimi-k2.7-code`, `kimi-k2.6`, `deepseek-v4-pro`, `deepseek-v4-flash`, `mimo-v2.5`, `mimo-v2.5-pro`, `hy3` |
| `/messages` (`format: "anthropic"`) | `minimax-m3`, `minimax-m2.7`, `minimax-m2.5`, `qwen3.8-max`, `qwen3.7-max`, `qwen3.7-plus`, `qwen3.6-plus` |
| `/responses` (`format: "responses"`) | `grok-4.5`, `gpt-5.6-luna` |

**Model không có `format` đi qua endpoint mà client đang dùng, không tự động đổi sang `/chat/completions`.**
Cả hai URL đều được cấu hình cho `opencode_go`, nên client gọi `/v1/chat/completions` thì tới
`https://opencode.ai/zen/go/v1/chat/completions`; client gọi `/v1/messages` thì tới
`https://opencode.ai/zen/go/v1/messages` — kể cả với `kimi-k3` (nhóm `/chat/completions`). **Liệu gateway
OpenCode Go có chấp nhận model nhóm `/chat/completions` trên `/v1/messages` hay không chưa được xác minh**
(assumption #2 trong design spec OpenCode Go). Nếu gateway từ chối, thêm model entry tường minh:

```jsonc
{ "name": "glm-*",         "targets": [ { "credential": "opencode-go", "model": "*", "format": "openai" } ] },
{ "name": "kimi-*",        "targets": [ { "credential": "opencode-go", "model": "*", "format": "openai" } ] },
{ "name": "deepseek-v4-*", "targets": [ { "credential": "opencode-go", "model": "*", "format": "openai" } ] },
{ "name": "mimo-*",        "targets": [ { "credential": "opencode-go", "model": "*", "format": "openai" } ] },
{ "name": "hy3",           "targets": [ { "credential": "opencode-go", "model": "*", "format": "openai" } ] }
```

(Đặt chúng **trước** entry catch-all `*`: wildcard khớp theo thứ tự list.) Đây **không** phải preset đã ship —
`suggested_models` chỉ seed 4 entry đầu; các entry `openai` ở trên là ví dụ khắc phục thủ công.

**Namespace kế thừa format.** `opencode-go/minimax-m2.7` (namespace, §9) không dùng mặc định trơn: nó kế thừa
`thinking_level`/`thinking_force`/`format` của model entry đầu tiên (theo thứ tự list) có tên khớp `minimax-m2.7`
và có target trên credential `opencode-go` — ở đây là `minimax-*` → `format: "anthropic"`.

- Account usage và quota **không** được hỗ trợ cho kind này (`NoopAccountUsage`): OpenCode Go giới hạn theo
  đô-la ($12/5h, $30/tuần, $60/tháng), còn `QuotaRule` của proxy đếm request và token — không có phép quy đổi.
- Không có `thinking_level` nào được offer cho kind này; `reasoning_effort` client gửi được truyền thẳng qua path Responses.

> **Trạng thái xác minh:** các giá trị URL, auth và bảng model ở trên lấy từ tài liệu OpenCode Go và từ preset
> đã implement; **chưa được gọi thử với API thật** (cần subscription key). Xem "Assumptions and risks" trong
> `docs/superpowers/specs/2026-08-14-opencode-go-provider-design.md`.

### 6.9 Meta Muse Code

```jsonc
// credentials[]
{
  "name": "muse",
  "kind": "muse",
  "auth": { "type": "bearer", "value": "LLM|<id>|<secret>" },
  "anthropic_base_url": "https://api.meta.ai",
  "openai_base_url": "https://api.meta.ai/v1"
}
// models[]
{ "name": "muse-*", "targets": [ { "credential": "muse", "model": "*" } ] }
```

- Dùng subscription **Muse Code** của tài khoản Meta. Cách lấy key được khuyến nghị: web UI/TUI → auth
  `login (muse)` (xem §7). Key cũng có thể dán tay từ dashboard Meta Model API (`META_API_KEY`) với auth
  `bearer` hoặc `api_key`.
- Key `LLM|…` không hết hạn và không cần refresh. Login lại chỉ cần khi Meta thu hồi key.
- Không có account usage (`NoopAccountUsage`) và không có `thinking_level`.

> **Trạng thái xác minh:** endpoint device login và mint key lấy từ dự án bên thứ ba `opencodex`, **không phải
> tài liệu Meta**, và dùng client id của Muse Code. Meta có thể đổi hoặc chặn bất cứ lúc nào; khi đó vẫn dán
> key tay được. Xem `docs/superpowers/specs/2026-12-11-muse-provider-design.md`.

---

## 7. Thiết lập OAuth (Anthropic / OpenAI / Muse)

Không nhập token tay — dùng web UI (trang **Credentials** → Sign in) hoặc TUI:

```bash
cargo run -p proxy       # terminal 1
cargo run -p proxy-tui   # terminal 2
```

Trong TUI: chọn credential → **Edit Auth** → chọn OAuth → trình duyệt mở trang authorize → đăng nhập → copy
`code` (phần trước `#`) dán lại vào TUI. Config được ghi `*_oauth` và background task tự refresh (mỗi 60s, khi
còn <5 phút trước hạn; retry 1 lần nếu gặp 401).

Các endpoint OAuth (`/admin/oauth/{anthropic,openai}/{start,complete}`, `/admin/oauth/muse/{start,complete}`)
nhận `credential_name` (trước đây `provider_name`) trong body để chỉ credential sẽ bị thay auth.

**Muse (`login (muse)`)** là device login, không phải dán code: mở trang `auth.meta.com` và hiện một mã.
Đăng nhập tài khoản Meta, nhập mã, bấm Allow, rồi quay lại bấm Enter. Nếu chưa duyệt, màn hình chờ được giữ.
Khi xong, key subscription được lưu thành auth `bearer`.

---

## 8. Nhiều tài khoản cùng kind

Đặt nhiều credential cùng `kind` khác `name`, rồi gom chúng thành **một model entry nhiều target** (failover
hoặc round-robin), hoặc chọn thẳng bằng namespace (`<name>/<model>`):

```jsonc
// credentials[]
{ "name": "anthropic-work",     "kind": "anthropic", "auth": { "type": "api_key", "value": "sk-ant-work-..." } },
{ "name": "anthropic-personal", "kind": "anthropic", "auth": { "type": "api_key", "value": "sk-ant-personal-..." } }
// models[]
{
  "name": "*",
  "strategy": "round_robin",
  "targets": [
    { "credential": "anthropic-work",     "model": "*" },
    { "credential": "anthropic-personal", "model": "*" }
  ]
}
```

Failover (default) thử target theo thứ tự; `round_robin` chia đều và cho target nhận 429 nghỉ (cooldown) một lúc.

---

## 9. `models[]` — tên model → targets

Mỗi phần tử là một **model entry**: tên client gửi trong `"model"`, một `strategy`, và danh sách `targets` có thứ tự.
Đây là nơi **duy nhất** nói "model X đi đâu" (thay cho `routing[]` + alias `models[]` + `model_formats` cũ).

```jsonc
// PUT /admin/models  (hoặc trang Models trên web UI) — thay TOÀN BỘ danh sách
{
  "models": [
    {
      "name": "smart",                 // tên ảo: client gửi "smart"
      "strategy": "failover",          // "failover" (default) hoặc "round_robin"
      "targets": [
        { "credential": "anthropic-work", "model": "claude-sonnet-4-5", "thinking_level": "high", "thinking_force": false },
        { "credential": "zai",            "model": "glm-5" }
      ]
    },
    {
      "name": "minimax-*",             // wildcard: khớp mọi model bắt đầu bằng minimax-
      "targets": [ { "credential": "minimax", "model": "*" } ]   // "*" = gửi nguyên tên client yêu cầu
    },
    {
      "name": "*",                     // catch-all
      "targets": [ { "credential": "anthropic-work", "model": "*" } ]
    }
  ]
}
```

**Target** (`ModelTargetPayload`):

| Field | Default | Ý nghĩa |
|---|---|---|
| `credential` | — | Tên credential (phải tồn tại, không `disabled`). |
| `model` | — | Model gửi lên upstream; **`"*"` = gửi nguyên tên model client yêu cầu** (dùng với wildcard). |
| `thinking_level` | `unset` | Mức suy nghĩ cho model này, trong danh sách của `kind` credential (§5c). |
| `thinking_force` | `false` | `true`: đè giá trị client gửi; `false`: chỉ điền khi client bỏ trống. |
| `format` | `null` | Ép wire format `anthropic` / `openai` / `responses` (§5d). |

**Thứ tự resolve (`RoutingProvider`):**

1. **Tên khớp chính xác** một `models[].name` (không phải wildcard). Thắng cả namespace và wildcard — tên có thể chứa `/`.
2. **Namespace `credential/model`**: target = credential đó, model upstream = phần sau dấu `/`. Credential `monitor`/`disabled`
   không resolve (§5e); namespace không tồn tại trả `400 unknown provider namespace '…'`. Namespace **kế thừa**
   `thinking_level`, `thinking_force` và `format` từ model entry **đầu tiên** (theo thứ tự list, tên chính xác hoặc wildcard)
   có tên khớp model upstream *và* có target trên cùng credential; không có entry như vậy thì dùng mặc định (`unset`, không ép format).
3. **Wildcard** (tên chứa `* ? [ {`), entry khớp **đầu tiên theo thứ tự list**. Entry tên `*` là catch-all — đặt **cuối**.

Không entry nào khớp → `400 no model entry matches model '…'`. Entry mà *mọi* target đều `monitor` bị bỏ qua và request rơi xuống
bước khớp kế tiếp (§5e).

- Mỗi target **ghi đè `model` trong body** trước khi gửi (trừ `"*"`); dịch format, failover, cooldown 429, affinity, quota và
  `max_concurrent` hoạt động như trước (quota và concurrency tính theo **credential**).
- Validate: xem §1. Không xóa được credential đang được target nhắc tới (409).
- `GET /v1/models` liệt kê **tên mọi model entry** (owned_by `cli-router`) theo thứ tự list — entry wildcard hiện bằng
  pattern của nó. Gửi header `anthropic-version` để nhận shape Anthropic.

Mỗi response từ data plane có header `x-cli-router-provider` (tên **credential** phục vụ) và `x-cli-router-model`
(model thật đã gửi upstream). Request log lưu cả hai (`provider`, `upstream_model`) và tính giá theo model thật.
Cột/field `provider` trong log, usage, account và status giữ nguyên tên — nó chứa tên credential.

## 10. Retry và timeout (`router`)

Sửa qua `PUT /admin/settings` (field `router`) hoặc trang **Settings** trên web UI; bỏ trống `router` thì giữ nguyên
giá trị cũ. Áp dụng ngay khi lưu.

| field | giá trị | ý nghĩa |
|---|---|---|
| `num_retries` | 0–5, mặc định 0 | số lần thử lại thêm khi gặp lỗi tạm thời |
| `request_timeout_secs` | 1–3600 hoặc `null` (mặc định) | timeout mỗi lần gọi upstream, tính tới khi có response header |

- **Được retry:** lỗi mạng, timeout, và response buffered 429 / 500 / 502 / 503 / 504 / 529.
  Không retry 4xx khác, response streaming đã bắt đầu, hay 429 do quota/cooldown của chính proxy.
- **Delay:** `min(500ms · 2^n, 8s)`; `retry-after` ≤ 8s thì chờ đúng giá trị đó, > 8s thì trả luôn
  response cho client.
- Timeout ở một target → chuyển target kế (failover) hoặc cooldown target (round-robin); nếu là
  lần cuối, client nhận **504** `{"error":{"type":"timeout_error",…}}`. Stream đã bắt đầu vẫn dùng
  idle timeout 180s như cũ.

## 11. Endpoint tương thích OpenAI

- `POST /v1/responses` — OpenAI Responses API, dịch sang Chat Completions rồi đi qua routing như
  `/v1/chat/completions` (dùng được với mọi provider, kể cả Anthropic). Hỗ trợ `instructions`,
  `input` (string hoặc item `message` / `function_call` / `function_call_output`; item `reasoning`
  bị bỏ), function tools, `tool_choice`, `max_output_tokens`, `temperature`, `top_p`,
  `reasoning.effort`, `text.format` (json_schema/json_object) và `stream`. **Không** hỗ trợ
  `previous_response_id` (trả 400) và tool không phải function.
- `GET /v1/models` — xem §9.
- `GET /metrics` — Prometheus (chỉ loopback, như `/admin/*`): `cli_router_requests_total`,
  `cli_router_tokens_total`, `cli_router_cost_usd_total` theo `provider`/`model` (model thật),
  histogram `cli_router_request_duration_seconds` theo `provider`, gauge
  `cli_router_requests_in_flight`. Số liệu tính từ lúc proxy khởi động.

---
## 12. Admin API, web UI, TUI

**Admin API** (loopback-only; mọi route config tuần tự hóa dưới một write lock):

| Route | Việc |
|---|---|
| `GET` / `PUT /admin/config` | Đọc / **thay toàn bộ** config (`ConfigPayload`). |
| `POST /admin/credentials` | Thêm credential (409 nếu trùng tên). |
| `PUT /admin/credentials/{name}` | Sửa / đổi tên (body `CredentialUpdateRequest`, `keep_stored_auth` giữ token đang lưu). 409 nếu đổi tên một credential đang được model/quota dùng, hoặc đổi sang tên đã có. |
| `DELETE /admin/credentials/{name}` | Xóa; 409 kèm danh sách target/quota rule còn nhắc tới. |
| `POST /admin/credentials/{name}/test` | Ping credential bằng một request tối thiểu. |
| `GET /admin/credential-kinds` | Metadata từng kind: URL mặc định, auth, `thinking_levels`, quirk, `suggested_models`, `login_flow`. |
| `PUT /admin/models` | Thay cả model list. |
| `PUT /admin/quota` | Thay quota rules (`provider` = tên credential). |
| `PUT /admin/settings` | Port, DB paths, `affinity`, `router` (retries/timeout). |

Đã **xóa**: `/admin/providers*`, `/admin/routing`, `/admin/provider-kinds`. Các route đó trả 404/405.

**Web UI** (`/ui`): **Credentials** (kind, auth, URL, mode, `max_concurrent`, quirk theo kind, sign-in, test — không có
thinking/format), **Models** (một danh sách gộp rule + alias: tên, strategy, targets có credential / model / thinking /
force / format; "Add from template" dùng `suggested_models`), **Quota**, **Settings** (affinity, retries/timeout, port),
cùng Status / Requests / Usage / Account. Trang Routing đã bị xóa.

**proxy-tui**: tab **Credentials** (thêm/sửa/xóa, OAuth và Muse login, test, usage/account) và tab **Models** **chỉ đọc**
(thêm/sửa model bằng web UI hoặc `PUT /admin/models`); TUI luôn round-trip nguyên `models` và `router` khi `put_config`.
TUI chặn xóa/đổi tên/`disabled` một credential còn được model nhắc tới (giống 409 của daemon).

## 13. Migration từ config cũ (V17/V18)

Chỉ có **một chiều**, không có down-migration và **không có tương thích ngược** (config `providers`/`routing`, các
route `/admin/providers*`, `/admin/routing`, field `model_formats`, `provider_name` ở OAuth đều đã bỏ; proxy-tui cũ có
thể không nói chuyện được với proxy mới — cài lại).

- **V17** tạo bảng `credentials` + `models` và copy từ `providers` + `routing_rules` + `model_aliases` (cùng thứ tự,
  giữ nguyên mọi cột `auth_*` — OAuth token và key **không mất**, không cần login lại). **V18** copy lại một lần nữa (để
  bắt các sửa đổi của binary V17 sau đó) rồi **DROP** `providers`, `routing_rules`, `model_aliases` trong cùng transaction.
  Bảng `requests` và `quota_rules` không đổi. Copy lỗi (vd. cột `targets` của alias không phải JSON hợp lệ) thì migration
  trả lỗi và `user_version` giữ nguyên 17, bảng cũ còn nguyên.
- Rule `{match, provider, fallback[], strategy}` → model entry tên = glob của rule, targets `[provider, ...fallback]`,
  `model: "*"`, mang `thinking_level/force` cũ của provider; alias → model entry (thinking lấy từ provider); thứ tự rule
  (`priority`, rồi id) giữ làm vị trí trong list; alias đứng trước rule (tên chính xác nên chỉ cần ưu tiên giữa các wildcard).
- `model_formats` của provider (`glob=format`) → model entry tên `glob`, target `model: "*"` + `format`, đặt **trước** rule
  catch-all `*` đầu tiên có provider đó làm primary (để vẫn thắng), hoặc **sau cùng** nếu không có rule `*` như vậy.
  Provider `disabled` không sinh entry.

**Giới hạn đã biết** (không tự sửa — kiểm tra sau khi migrate):

1. **Mất format ép buộc cho provider chỉ là fallback.** Provider từng có `model_formats` nhưng chỉ được nhắc tới như
   *fallback* của rule (không phải primary của rule nào, hoặc primary của rule hẹp hơn `*`) sẽ **mất** wire format ép buộc
   sau migrate: entry format của nó không được hoist lên trước rule. Hãy đặt `format` tường minh trên target tương ứng.
2. **`PUT /admin/config` thiếu `models` hoặc `router` thì xóa chúng.** `ConfigPayload.models` và `.router` là
   `serde(default)`: payload cũ (hoặc client cũ) không có hai field này sẽ làm model list rỗng / router về mặc định, và
   config rỗng model nghĩa là không model nào resolve. Dùng endpoint theo section (`PUT /admin/models`, `PUT /admin/settings`)
   thay vì ghi đè cả config.
3. **Entry trùng tên bị bỏ (kèm `warn!`).** Nếu config cũ có hai rule/alias cùng tên (cùng glob hay cùng tên alias),
   migration giữ cái **đầu** (khớp hành vi first-match-wins cũ) và bỏ cái sau với một dòng cảnh báo trong log.
4. **Rule literal đứng sau một glob đã khớp nó nay đi tới credential của chính nó.** Migration giữ nguyên thứ tự list cũ,
   nhưng tên không chứa glob thành entry **chính xác**, và tên chính xác được kiểm tra **trước** mọi wildcard. Vì vậy một rule
   literal đặt **sau** một rule catch-all/wildcard cũng khớp nó (vd. `*`→`minimax` rồi `deepseek`→`deepseek`) — trước đây bị che
   (first-match-wins) — giờ route tới credential riêng. Migration ghi một `warn!` (chỉ tên model + tên credential) cho từng
   trường hợp; nếu muốn giữ hành vi cũ, xóa entry literal đó khỏi `models[]`.
5. Truy cập chỉ bằng **namespace** (vd. `opencode-go/minimax-m2`) không còn tự lấy `model_formats` của provider; nó kế
   thừa từ model entry khớp đầu tiên (§9, bước 2). Nếu không có entry nào, dùng mặc định.

---

## Tham chiếu chéo

- Resolve model / load balancing / namespace / retry: `crates/proxy/src/adapters/providers/routing.rs`; dựng router từ config: `builder.rs` (`build_from_model_list`).
- Responses API: `crates/proxy/src/adapters/translation/responses_to_chat.rs`; metrics: `crates/proxy/src/adapters/metrics.rs`.
- Kiểu dữ liệu config (`CredentialConfig`, `ModelEntry`, `ModelTarget`, `validate_model_list`): `crates/proxy/src/config.rs`; payload wire: `crates/proxy-admin-api/src/lib.rs`.
- Default URL & xử lý auth từng kind: `crates/proxy/src/adapters/providers/{upstream,anthropic,zai,deepseek,openai,codex,minimax,kimi}.rs` (`default_urls`, `suggested_models` trong `upstream.rs`).
- Migration: `crates/proxy/src/adapters/storage/{schema,legacy_migration}.rs`; test `crates/proxy/tests/model_list_migration.rs`.
- Thiết kế: `docs/superpowers/specs/2026-12-13-model-list-split-design.md`; plan `docs/superpowers/plans/2026-12-13-model-list-split.md`.

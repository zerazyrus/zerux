# STATE - in-flight work
Updated: 2026-12-24 by omp (claude-opus) on zera's Mac

## Goal
Zerux công khai trên GitHub, phát hành ngay trong repo này.

## Checklist
- [x] 0.2.0 phát hành 23/12/2026
- [x] Repo và app chỉ mang tên Zerux
- [x] Repo công khai, runner và phát hành chung một chỗ
- [ ] Ra 0.2.1, thử nút cập nhật từ 0.2.0

## Current
Antigravity (`agy acp`) đã chạy thật; Codex và Claude chỉ mới chạy với agent giả trong `crates/server/tests/`.

## Next
1. Phát hành 0.2.1 rồi cập nhật app 0.2.0 trên máy anh bằng nút trong app.
2. Có tài khoản Codex/Claude: chạy thật mỗi bên một thread, kể cả ứng dụng MCP, `/goal`, `/compact`.
3. Để sau: giảm CPU, chữ ký Developer ID + notarize, trình duyệt mặc định, theme bằng file, chính sách quản trị.

## Blockers / open questions
- Chạy thử UI: link pair chỉ dùng được một lần, mỗi lần chạy harness phải bật lại `serve`.
- Lấy bản cập nhật của giao diện gốc: script đổi tên ở `../zerux-upstream/` (ngoài repo), chạy lên nguồn mới trước khi merge.

# PMS, git, SFTP trong Zerux

Đem từ Codezera sang (29/12/2026), dùng y như bên đó. Lõi Rust ở `crates/{pms,git-graph,sftp}`, CLI ở `crates/pms-cli`, giao diện ở `ui/apps/web/src/daily/{pms,changes,git-graph,sftp}`.

## Cách nối
- Một RPC `daily.call` (`crates/server/src/daily.rs`): `{tool, action, args}`; thao tác git của Source Control ở `crates/server/src/vcs/changes.rs`. Không có luồng sự kiện: giao diện đọc lại sau mỗi thao tác.
- Source Control, Git Graph, SFTP, Task là tab ở khung phải (`rightPanelStore.ts`). Diff giữ nguyên, là thay đổi theo lượt của agent.
- Tasks: dòng ở thanh trái, trang `/tasks`; tài khoản ở Settings > Integrations. Phần PMS luôn tiếng Việt (`daily/pms/vi.json`), không qua gt-react.
- Thread nào mở từ task nào: lưu ở localStorage (`zerux:pms:links`), nên máy khác không thấy tab Task.
- `zerux pms` chạy thẳng trong tiến trình CLI, không cần app đang mở; tài khoản PMS nằm trong kho khoá của hệ điều hành. `zerux pms guide` in hướng dẫn cho agent; nút cài skill ghi `~/.agents/skills/zerux-pms`.
- SFTP: cấu hình theo dự án, mọi worktree dùng chung (`sftp-connections.json`, `ssh-targets.json` trong thư mục dữ liệu). Nhập từ Codezera chỉ đọc file bên đó.

## Khác Codezera
- Source Control: không tạo PR, ghi chú review, submodule, so với nhánh gốc, AI sửa xung đột, rebase, force push.
- Git Graph: "Open all changes" đi từng file; "Explain changes" điền sẵn ô chat.
- SFTP: so sánh chỉ đọc; host SSH thêm và gỡ được, không sửa được; menu chuột phải trong trình soạn thảo không có mục SFTP.

## Kiểm
- `crates/pms/tests/parity`: đối chiếu với kết quả ghi từ bản TypeScript, có máy chủ PMS giả ở `mock.rs`. Tên trong fixture là tên đặt; giữ thứ tự chữ cái khi đổi.
- Chưa thử: tài khoản PMS thật, sudo khi tải lên, Windows và Linux.

# PMS, git, SFTP trong Zerux

Đem từ Codezera sang (29/12/2026): chức năng như bên đó, giao diện theo phong cách sẵn có của Zerux. Lõi Rust ở `crates/{pms,git-graph,sftp}`, CLI ở `crates/pms-cli`, giao diện ở `ui/apps/web/src/daily/{pms,changes,git-graph,sftp}`.

## Cách nối
- Một RPC `daily.call` (`crates/server/src/daily.rs`): `{tool, action, args}`; thao tác git của Source Control ở `crates/server/src/vcs/changes.rs`. Không có luồng sự kiện: giao diện đọc lại sau mỗi thao tác.
- Source Control, Git Graph, SFTP, Task là tab ở khung phải (`rightPanelStore.ts`). Diff giữ nguyên, là thay đổi theo lượt của agent.
- Hàng Changes ở bảng chi tiết thread mở Source Control (server không có thì mở Diff). Số dòng ở hàng đó tính so với nhánh gốc khi có, còn Source Control chỉ liệt kê thay đổi chưa commit.
- Tasks: nút ở chân thanh trái cạnh Settings và Usage, mở `/tasks` dạng cửa sổ nổi; bấm một dòng mở popup lớn (`pms-item-dialog.tsx`). Tài khoản ở Settings > Integrations.
- Form ticket: ô sửa được khai ở `core.rs` (`TICKET_*_FIELDS`) và `PMS_TICKET_EDIT_FIELDS`. Mô tả và ba ô người lưu qua web `SaveAjax` (OpenAPI cắt mô tả sau dấu `<`), còn lại qua OpenAPI `update`. Followers do PMS tự suy ra từ người được giao nên chỉ đọc.
- Chữ có định dạng HTML thì khoá tới khi bấm "Edit as plain text", vì lưu lại sẽ mất định dạng. PMS tự bỏ dấu `/` đứng sau dấu cách ở mọi ô chữ trừ mô tả và tiêu đề gửi qua web; bản web của PMS cũng vậy.
- Nhãn PMS luôn tiếng Anh ở mọi ngôn ngữ của app, qua `pmsText` (`daily/pms/pms-text.ts`), không qua gt-react; dữ liệu ticket giữ nguyên như PMS trả về. Prompt quy trình cho agent (`pms-workflow.ts`) và nội dung báo cáo vẫn tiếng Việt.
- Giao diện chỉ dùng `~/components/ui/*` và token màu của app, không có bộ thành phần riêng cho `daily/`.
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

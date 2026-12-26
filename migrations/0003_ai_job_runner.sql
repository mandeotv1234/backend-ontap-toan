-- Máy thầy và máy chủ dùng chung database, nên mỗi bên chỉ được dọn việc của mình khi khởi động lại.
alter table ai_jobs add column runner text not null default 'api' check (runner in ('api', 'claude-code'));

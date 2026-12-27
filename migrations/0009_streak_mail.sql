-- Học sinh tắt được email nhắc học trong trang Tài khoản.
alter table users add column streak_mail boolean not null default true;
-- Ngày học cuối của chuỗi đã nhắc gần nhất: mỗi chuỗi bị đứt chỉ nhắc một lần.
alter table users add column streak_mailed date;

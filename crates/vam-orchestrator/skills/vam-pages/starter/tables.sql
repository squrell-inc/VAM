-- One row per to-do
create table todo (
  id integer primary key,
  title text not null,
  due date,  -- the day it must be done, like 2026-12-24
  done integer not null default 0  -- 1 when done
);

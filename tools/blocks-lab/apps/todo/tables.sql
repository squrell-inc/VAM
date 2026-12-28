create table if not exists todo (id integer primary key, title text not null, status text not null default 'open');

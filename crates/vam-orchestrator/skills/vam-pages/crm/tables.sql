-- one row per person
create table person (id integer primary key, name text not null, company text not null);
-- moves: deal.stage Lead > Offer | Lost, Offer > Won | Lost
create table deal (id integer primary key, person integer not null, title text not null, value real not null, stage text not null);
-- one row per talk or note
create table talk (id integer primary key, person integer not null, at date not null, what text not null);

create table if not exists person (id integer primary key, name text not null, company text not null, since text not null);
create table if not exists deal (id integer primary key, person integer not null, title text not null, value integer not null, stage text not null, closed text);
create table if not exists talk (id integer primary key, person integer not null, at text not null, what text not null);
create index if not exists talk_person on talk(person, at);
create index if not exists deal_person on deal(person);
create index if not exists deal_stage on deal(stage, value);
create index if not exists person_name on person(name);
-- moves: deal.stage Lead > Offer | Lost, Offer > Won | Lost

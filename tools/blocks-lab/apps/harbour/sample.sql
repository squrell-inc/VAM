create temp table f(i integer primary key, n text); insert into f(n) values ('Mira'),('Tom'),('Lucy'),('Jonas'),('Ana'),('Noor'),('Pavel'),('Ines'),('Kofi'),('Lena'),('Hugo'),('Asha'),('Owen'),('Yuki'),('Sara'),('Emil'),('Zoe'),('Ravi'),('Maya'),('Luca');
create temp table l(i integer primary key, n text); insert into l(n) values ('Shah'),('Hale'),('Tan'),('Berg'),('Costa'),('Lind'),('Novak'),('Moreau'),('Mensah'),('Keller'),('Rossi'),('Iyer'),('Price'),('Sato'),('Haddad'),('Voss'),('Marsh'),('Patel'),('Quinn'),('Weber');
create temp table c(i integer primary key, n text); insert into c(n) values ('Harbour Books'),('Elm Bakery'),('Studio Nord'),('Berg Tools'),('Costa Travel'),('Finch & Co'),('Blue Mill'),('Kite Labs'),('Oak Dental'),('Pine Yoga'),('North Ferry'),('Lumen Film');
insert into person(name, company, since) with recursive s(x) as (select 0 union all select x+1 from s where x < 4999)
  select (select n from f where i = 1 + (x*7919 % 101) % 20) || ' ' || (select n from l where i = 1 + (x*104729 % 211) % 20), (select n from c where i = 1 + (x*5 + x/7) % 12), date('2026-12-01', '-' || (30 + x % 900) || ' days') from s;
insert into talk(person, at, what) with recursive s(x) as (select 0 union all select x+1 from s where x < 19999)
  select 1 + (x*13) % 5000, date('2026-12-27', '-' || ((x*7919 % 1009) * (1 + x % 3) % 400) || ' days'), case x % 4 when 0 then 'Called, wants a new offer' when 1 then 'Sent the price list' when 2 then 'Met at the fair' else 'Asked for a call in spring' end from s;
update talk set at = date(at, '-2 days') where strftime('%w', at) = '0' and id % 5 > 0;
update talk set at = date(at, '-1 day') where strftime('%w', at) = '6' and id % 3 > 0;
insert into deal(person, title, value, stage, closed) with recursive s(x) as (select 0 union all select x+1 from s where x < 1499)
  select 1 + (x*7919) % 5000, case x % 3 when 0 then 'Yearly plan' when 1 then 'Shop refit' else 'Autumn order' end || ' ' || (100 + x), 400 + (x*997) % 9000, case when x % 10 < 4 then 'Lead' when x % 10 < 7 then 'Offer' when x % 10 < 9 then 'Won' else 'Lost' end, case when x % 10 in (7, 8) then date('2026-12-27', '-' || ((x*31 + (x*7919 % 97)) % 330) || ' days') end from s;
drop table f; drop table l; drop table c;

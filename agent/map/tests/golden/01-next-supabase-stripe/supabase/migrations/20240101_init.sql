create table public.profiles (id uuid primary key);
alter table public.profiles enable row level security;
create table public.orders (id uuid primary key);

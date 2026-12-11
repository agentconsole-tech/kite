CREATE TABLE "public"."Accounts" (id int);
ALTER TABLE "public"."Accounts" ENABLE ROW LEVEL SECURITY;
insert into storage.buckets (id, name, public) values ('avatars', 'avatars', true);

"use server";

import { headers } from "next/headers";
import { redirect } from "next/navigation";
import { getAuth, requireSameOrigin, startSignIn } from "@/lib/auth";

export async function signIn() {
  await requireSameOrigin();
  await startSignIn();
}

export async function signOut() {
  await requireSameOrigin();
  await getAuth().api.signOut({ headers: await headers() });
  redirect("/");
}

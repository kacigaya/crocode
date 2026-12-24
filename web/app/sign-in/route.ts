import { redirect } from "next/navigation";
import { hasSignedInBefore, startSignIn } from "@/lib/auth";

export async function GET() {
  if (!(await hasSignedInBefore())) redirect("/");
  await startSignIn();
}

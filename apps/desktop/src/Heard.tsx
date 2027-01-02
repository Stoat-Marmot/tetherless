import type { Company } from "./api";

/** In front of any change to the group: whether others would hear of it. The app refuses it too. */
export function Heard({ company }: { company: Company }) {
  if (company === "enough") return null;
  return (
    <p className="heard" role="status">
      {company === "nobody"
        ? "You are not connected to anyone in the group, so this has to wait. Someone else may be changing the group too, and then it would split."
        : "Neither the owner nor another admin has been online since you opened Tetherless. If one of them has changed the group too, it may split for a while. If this can wait, try again once one of them is here."}
    </p>
  );
}

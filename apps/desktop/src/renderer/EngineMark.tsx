import { monogram } from "./engines";
import "./engines.css";

/** An external engine's mark: its name's initials in a quiet tile. Every
 * engine has one, known or not, with no artwork to fetch or fall behind. */
export function EngineMark(props: { name: string; size?: "sm" | "md" | "lg" }) {
  return (
    <span class="engine-mark" data-size={props.size ?? "md"} aria-hidden="true">
      {monogram(props.name)}
    </span>
  );
}

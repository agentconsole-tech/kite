import type { BrainState } from "../../types/brain";

export default function Mascot({ state, size = 176 }: { state: BrainState; size?: number }) {
  return (
    <div
      className={`mascot mascot-${state}`}
      style={{ width: size, height: size }}
      aria-hidden
    >
      <span className="mascot-antenna" />
      <div className="mascot-head">
        <span className="mascot-eye mascot-eye-left" />
        <span className="mascot-eye mascot-eye-right" />
      </div>
      <div className="mascot-body">
        <div className="mascot-core">
          <span className="mascot-core-ring" />
        </div>
      </div>
      <span className="mascot-shadow" />
    </div>
  );
}

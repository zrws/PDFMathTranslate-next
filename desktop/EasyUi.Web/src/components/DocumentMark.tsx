import { ArrowUp, Plus, Sigma } from 'lucide-react';

// A miniature of the app's paper-and-sigma mark. Only the three sheets move.
export function DocumentMark() {
  return <span aria-hidden="true" className="document-mark">
    <span className="sheet sheet-left" />
    <span className="sheet sheet-right" />
    <span className="sheet sheet-front">
      <Sigma size={21} strokeWidth={2.2} />
      <span className="sheet-line" /><span className="sheet-line" /><span className="sheet-line" />
    </span>
    <span className="add-seal"><Plus size={16} /><ArrowUp size={16} /></span>
  </span>;
}

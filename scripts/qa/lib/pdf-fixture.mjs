/** The colour of the band a fixture PDF page carries. The app draws nothing
 * in it, so a capture with this colour shows that the page itself was drawn;
 * a script can't see into a PDF viewer. */
export const PDF_FIXTURE_MARK = [214, 28, 186];

/** A one-page PDF that says `text` above a band of {@link PDF_FIXTURE_MARK},
 * with exact cross-reference offsets. */
export function pdfFixture(text) {
  const [red, green, blue] = PDF_FIXTURE_MARK.map((channel) => (channel / 255).toFixed(3));
  const stream = `${red} ${green} ${blue} rg 40 60 340 60 re f 0 g BT /F1 28 Tf 40 160 Td (${text}) Tj ET`;
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 297] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
    `<< /Length ${stream.length} >>\nstream\n${stream}\nendstream`,
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
  ];
  let body = "%PDF-1.4\n";
  const offsets = objects.map((object, index) => {
    const offset = body.length;
    body += `${index + 1} 0 obj\n${object}\nendobj\n`;
    return offset;
  });
  const table = body.length;
  body += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const offset of offsets) body += `${String(offset).padStart(10, "0")} 00000 n \n`;
  body += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${table}\n%%EOF\n`;
  return Buffer.from(body, "latin1");
}

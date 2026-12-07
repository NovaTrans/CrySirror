// SPDX-License-Identifier: MPL-2.0
using System;
using System.Text;
using System.Xml;

public static class XmlCharacterWrites
{
    public static int MixedAttribute()
    {
        var result = new StringBuilder();
        var settings = new XmlWriterSettings { OmitXmlDeclaration = true };
        using (var writer = XmlWriter.Create(result, settings))
        {
            writer.WriteStartElement("r");
            writer.WriteStartAttribute("a");
            writer.WriteString("<");
            writer.WriteRaw("&quot;");
            writer.WriteRaw("!&#38;!".ToCharArray(), 1, 5);
            writer.WriteChars("$_&_$".ToCharArray(), 1, 3);
            writer.WriteCharEntity('a');
            writer.WriteEntityRef("lt");
            writer.WriteSurrogateCharEntity('\uDE42', '\uD83D');
            writer.WriteEndAttribute();
            writer.WriteStartAttribute("empty");
            writer.WriteRaw(new char[1], 0, 0);
            writer.WriteEndElement();
        }
        return result.ToString() == "<r a=\"&lt;&quot;&#38;_&amp;_&#x61;&lt;&#x1F642;\" empty=\"\" />" ? 0 : 1;
    }

    public static int InvalidSlice()
    {
        using (var w = XmlWriter.Create(new StringBuilder()))
        {
            w.WriteStartElement("r");
            try { w.WriteChars(new char[1], 1, 1); }
            catch (ArgumentOutOfRangeException) { return 0; }
            return 1;
        }
    }

    public static int NamespaceEntity()
    {
        var xml = new StringBuilder();
        using (var w = XmlWriter.Create(xml, new XmlWriterSettings { OmitXmlDeclaration = true }))
        {
            w.WriteStartElement("r");
            w.WriteStartAttribute("xmlns", "p", null);
            w.WriteString("urn:");
            w.WriteEntityRef("amp");
            w.WriteCharEntity('x');
            w.WriteSurrogateCharEntity('\uDE42', '\uD83D');
            w.WriteEndAttribute();
            if (w.LookupPrefix("urn:&x🙂") != "p") return 1;
        }
        return xml.ToString() == "<r xmlns:p=\"urn:&amp;&#x78;&#x1F642;\" />" ? 0 : 1;
    }

    public static int Main() { return MixedAttribute() | InvalidSlice() | NamespaceEntity(); }
}

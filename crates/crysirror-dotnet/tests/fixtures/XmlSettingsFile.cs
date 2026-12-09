// SPDX-License-Identifier: MPL-2.0
using System;
using System.IO;
using System.Text;
using System.Xml;

public static class XmlSettingsFile {
    public static int WriteAndRead(string path, string expectedNewLine) {
        if (Environment.NewLine != expectedNewLine) return 1;
        var settings = new XmlWriterSettings { Indent = true, Encoding = Encoding.UTF8 };
        if (settings.NewLineChars != expectedNewLine) return 2;
        using (XmlWriter x=XmlWriter.Create(path,settings)) {
            x.WriteStartDocument();x.WriteStartElement("settings");
            x.WriteElementString("voice", "蝶 & <sky>");
            x.WriteElementString("level", "0.25");
            x.WriteEndElement();x.WriteEndDocument();
        }
        byte[] data=File.ReadAllBytes(path);
        if (data.Length<4 || data[0]!=239 || data[1]!=187 || data[2]!=191) return 3;
        string text=Encoding.UTF8.GetString(data,3,data.Length-3);
        string want="<?xml version=\"1.0\" encoding=\"utf-8\"?>"+expectedNewLine+"<settings>"+expectedNewLine+
          "  <voice>蝶 &amp; &lt;sky&gt;</voice>"+expectedNewLine+"  <level>0.25</level>"+expectedNewLine+"</settings>";
        return text==want ? 0 : 4;
    }
    public static int Main(string[] args) {return WriteAndRead(args[0],Environment.NewLine);}
}

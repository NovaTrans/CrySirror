// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
public static class PlayerBuildInfo {
    public static int Check(string guid, bool pro, string version, string cloud) {
        if (Application.buildGUID != guid) return 1;
        if (Application.HasProLicense() != pro) return 2;
        if (Application.version != version) return 3;
        if (Application.cloudProjectId != cloud) return 4;
        return 0;
    }
}

//! Additional object-model contracts, using the .NET 8 framework identities.
use super::IntrinsicParameter;
pub(super) fn traits(name: &str) -> Option<u8> {
    Some(match name {
        "System.Collections.ObjectModel.ObservableCollection`1" => 8,
        "System.Collections.ObjectModel.ReadOnlyObservableCollection`1"
        | "System.Collections.ObjectModel.ObservableCollection`1+SimpleMonitor" => 0,
        "System.Collections.Specialized.NotifyCollectionChangedAction" => 12,
        "System.Collections.Specialized.INotifyCollectionChanged"
        | "System.ComponentModel.INotifyPropertyChanged" => 3,
        "System.Collections.Specialized.NotifyCollectionChangedEventArgs"
        | "System.Collections.Specialized.NotifyCollectionChangedEventHandler"
        | "System.ComponentModel.PropertyChangedEventArgs"
        | "System.ComponentModel.PropertyChangedEventHandler" => 0,
        // Non-generic collections (System.Collections.NonGeneric).
        "System.Collections.Stack" | "System.Collections.Queue" => 8,
        "System.Collections.Stack+StackEnumerator" | "System.Collections.Queue+QueueEnumerator" => 0,
        _ => return None,
    })
}
pub(super) fn parameters(name: &str) -> Option<&'static [IntrinsicParameter]> {
    match name {
        "System.Collections.ObjectModel.ObservableCollection`1"
        | "System.Collections.ObjectModel.ReadOnlyObservableCollection`1"
        | "System.Collections.ObjectModel.ObservableCollection`1+SimpleMonitor" => {
            Some(&[IntrinsicParameter {
                name: "T",
                flags: 0,
                constraints: &[],
            }])
        }
        _ => None,
    }
}
pub(super) fn assembly_name(name: &str) -> Option<&'static str> {
    traits(name).map(|_| {
        if name.starts_with("System.Collections.Stack") || name.starts_with("System.Collections.Queue") {
            "System.Collections.NonGeneric, Version=8.0.0.0, Culture=neutral, PublicKeyToken=b03f5f7f11d50a3a"
        } else {
            "System.ObjectModel, Version=8.0.0.0, Culture=neutral, PublicKeyToken=b03f5f7f11d50a3a"
        }
    })
}

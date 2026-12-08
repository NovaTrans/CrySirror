// SPDX-License-Identifier: MPL-2.0
//! Signature contracts for the classic Enumerable operators in an embedded CLR.
use super::*;

fn closed(vm: &mut Runtime, name: &str, arguments: &[TypeHandle]) -> TypeHandle {
    let mut ty = vm.builtin_type(name);
    ty.generic_args = (arguments.to_vec()).into();
    ty
}

impl Runtime {
    pub(super) fn linq_classic_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<()> {
        let (params, result) = self.linq_completion_shape(e, args)?;
        const SEQ: &str = "System.Collections.Generic.IEnumerable`1";
        const ORDER: &str = "System.Linq.IOrderedEnumerable`1";
        const FUNC: &str = "System.Func`2";
        const FUNC2: &str = "System.Func`3";
        let i32_ty = TypeHandle::builtin(8);
        let boolean = TypeHandle::builtin(2);
        let valid = if let [input, rest @ ..] = e.method_args.as_slice() {
            let sequence = closed(self, SEQ, std::slice::from_ref(input));
            let equality = closed(
                self,
                "System.Collections.Generic.IEqualityComparer`1",
                std::slice::from_ref(input),
            );
            let predicate = closed(self, FUNC, &[input.clone(), boolean.clone()]);
            let indexed_predicate = closed(
                self,
                FUNC2,
                &[input.clone(), i32_ty.clone(), boolean.clone()],
            );
            let unary = params == [sequence.clone()];
            let pred = params == [sequence.clone(), predicate.clone()];
            match (e.name.as_str(), rest) {
                ("Empty", []) => params.is_empty() && result == sequence,
                ("Repeat", []) => params == [input.clone(), i32_ty] && result == sequence,
                ("AsEnumerable", []) => unary && result == sequence,
                ("Take" | "Skip", []) => params == [sequence.clone(), i32_ty] && result == sequence,
                ("Concat", []) => {
                    params == [sequence.clone(), sequence.clone()] && result == sequence
                }
                ("Distinct", []) => {
                    (unary || params == [sequence.clone(), equality]) && result == sequence
                }
                ("DefaultIfEmpty", []) => {
                    (unary || params == [sequence.clone(), input.clone()]) && result == sequence
                }
                ("SequenceEqual", []) => {
                    (params == [sequence.clone(), sequence.clone()]
                        || params == [sequence.clone(), sequence, equality])
                        && result == boolean
                }
                ("Contains", []) => {
                    (params == [sequence.clone(), input.clone()]
                        || params == [sequence, input.clone(), equality])
                        && result == boolean
                }
                ("All", []) => pred && result == boolean,
                ("Any", []) => (unary || pred) && result == boolean,
                ("Count", []) => (unary || pred) && result == i32_ty,
                ("LongCount", []) => (unary || pred) && result == TypeHandle::builtin(10),
                ("ElementAt" | "ElementAtOrDefault", []) => {
                    params == [sequence, i32_ty] && result == *input
                }
                (
                    "First" | "FirstOrDefault" | "Single" | "SingleOrDefault" | "Last"
                    | "LastOrDefault",
                    [],
                ) => (unary || pred) && result == *input,
                ("Where", []) => {
                    (pred || params == [sequence.clone(), indexed_predicate]) && result == sequence
                }
                ("Select" | "SelectMany", [output]) => {
                    let output_seq = closed(self, SEQ, std::slice::from_ref(output));
                    let projected = if e.name == "SelectMany" {
                        &output_seq
                    } else {
                        output
                    };
                    let selector = closed(self, FUNC, &[input.clone(), projected.clone()]);
                    let indexed = closed(self, FUNC2, &[input.clone(), i32_ty, projected.clone()]);
                    (params == [sequence.clone(), selector] || params == [sequence, indexed])
                        && result == output_seq
                }
                ("OrderBy" | "OrderByDescending" | "ThenBy" | "ThenByDescending", [key]) => {
                    let ordered = closed(self, ORDER, std::slice::from_ref(input));
                    let source = if e.name.starts_with("Then") {
                        ordered.clone()
                    } else {
                        sequence
                    };
                    let selector = closed(self, FUNC, &[input.clone(), key.clone()]);
                    let comparer = closed(
                        self,
                        "System.Collections.Generic.IComparer`1",
                        std::slice::from_ref(key),
                    );
                    (params == [source.clone(), selector.clone()]
                        || params == [source, selector, comparer])
                        && result == ordered
                }
                ("GroupBy" | "ToLookup", [key, extra @ ..]) => {
                    self.linq_group_signature(&e.name, input, key, extra, &params, &result)
                }
                ("Join" | "GroupJoin", [inner, key, output]) => {
                    let inner_seq = closed(self, SEQ, std::slice::from_ref(inner));
                    let right = if e.name == "Join" { inner } else { &inner_seq };
                    let projection =
                        closed(self, FUNC2, &[input.clone(), right.clone(), output.clone()]);
                    let mut expected = vec![
                        sequence,
                        inner_seq,
                        closed(self, FUNC, &[input.clone(), key.clone()]),
                        closed(self, FUNC, &[inner.clone(), key.clone()]),
                        projection,
                    ];
                    if params.len() == 6 {
                        expected.push(closed(
                            self,
                            "System.Collections.Generic.IEqualityComparer`1",
                            std::slice::from_ref(key),
                        ));
                    }
                    params == expected && result == closed(self, SEQ, std::slice::from_ref(output))
                }
                ("SelectMany", [middle, output]) => {
                    let inner = closed(self, SEQ, std::slice::from_ref(middle));
                    let selector = closed(self, FUNC, &[input.clone(), inner.clone()]);
                    let indexed = closed(self, FUNC2, &[input.clone(), i32_ty, inner]);
                    let projection = closed(
                        self,
                        FUNC2,
                        &[input.clone(), middle.clone(), output.clone()],
                    );
                    (params == [sequence.clone(), selector, projection.clone()]
                        || params == [sequence, indexed, projection])
                        && result == closed(self, SEQ, std::slice::from_ref(output))
                }
                ("Aggregate", [accumulator, output]) => {
                    params
                        == [
                            sequence,
                            accumulator.clone(),
                            closed(
                                self,
                                FUNC2,
                                &[accumulator.clone(), input.clone(), accumulator.clone()],
                            ),
                            closed(self, FUNC, &[accumulator.clone(), output.clone()]),
                        ]
                        && result == *output
                }
                ("Aggregate", []) => {
                    params
                        == [
                            sequence,
                            closed(self, FUNC2, &[input.clone(), input.clone(), input.clone()]),
                        ]
                        && result == *input
                }
                ("Aggregate", [accumulator]) => {
                    params
                        == [
                            sequence,
                            accumulator.clone(),
                            closed(
                                self,
                                FUNC2,
                                &[accumulator.clone(), input.clone(), accumulator.clone()],
                            ),
                        ]
                        && result == *accumulator
                }
                _ => false,
            }
        } else {
            e.name == "Range"
                && params == [i32_ty.clone(), i32_ty.clone()]
                && result == closed(self, SEQ, &[i32_ty])
        };
        if valid { Ok(()) } else { Err(unsupported(e)) }
    }
    fn linq_group_signature(
        &mut self,
        name: &str,
        input: &TypeHandle,
        key: &TypeHandle,
        extra: &[TypeHandle],
        params: &[TypeHandle],
        result: &TypeHandle,
    ) -> bool {
        let seq = "System.Collections.Generic.IEnumerable`1";
        let comparer = closed(
            self,
            "System.Collections.Generic.IEqualityComparer`1",
            std::slice::from_ref(key),
        );
        let params = params
            .strip_suffix(std::slice::from_ref(&comparer))
            .unwrap_or(params);
        let source = closed(self, seq, std::slice::from_ref(input));
        let key_selector = closed(self, "System.Func`2", &[input.clone(), key.clone()]);
        let Some(selectors) = params.strip_prefix(&[source, key_selector]) else {
            return false;
        };
        // A third generic parameter can be either the selected element or the
        // projected result; the delegate's own signature distinguishes them.
        for with_element in [false, true] {
            let (element, rest, selectors) = if with_element {
                let Some((element, rest)) = extra.split_first() else {
                    continue;
                };
                let projection = closed(self, "System.Func`2", &[input.clone(), element.clone()]);
                let Some(selectors) = selectors.strip_prefix(&[projection]) else {
                    continue;
                };
                (element, rest, selectors)
            } else {
                (input, extra, selectors)
            };
            let expected = if name == "ToLookup" {
                if !selectors.is_empty() || !rest.is_empty() {
                    continue;
                }
                closed(
                    self,
                    "System.Linq.ILookup`2",
                    &[key.clone(), element.clone()],
                )
            } else {
                let output = match (rest, selectors) {
                    ([], []) => closed(
                        self,
                        "System.Linq.IGrouping`2",
                        &[key.clone(), element.clone()],
                    ),
                    ([output], [selector]) => {
                        let items = closed(self, seq, std::slice::from_ref(element));
                        if *selector
                            != closed(self, "System.Func`3", &[key.clone(), items, output.clone()])
                        {
                            continue;
                        }
                        output.clone()
                    }
                    _ => continue,
                };
                closed(self, seq, &[output])
            };
            if *result == expected {
                return true;
            }
        }
        false
    }
}

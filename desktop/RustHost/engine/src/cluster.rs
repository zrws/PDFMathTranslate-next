//! BabelDOC fallback lines use DBSCAN with min_samples=1. Every point is
//! a core point, so labels are connected components of the epsilon graph.
//! Sort by x to skip distant pairs. Never materialize an n by n matrix.
fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}
fn cluster(data: &[f64], dims: usize, eps: f64, labels: &mut [i32]) {
    let n = labels.len();
    let mut order: Vec<_> = (0..n).collect();
    order.sort_unstable_by(|&a, &b| data[a * dims].total_cmp(&data[b * dims]));
    let mut parent: Vec<_> = (0..n).collect();
    for (idx, &i) in order.iter().enumerate() {
        for &j in order[..idx].iter().rev() {
            let dx = data[i * dims] - data[j * dims];
            if dx > eps {
                break;
            }
            if dims == 2 && dx + (data[i * 2 + 1] - data[j * 2 + 1]).abs() > eps {
                continue;
            }
            let a = root(&mut parent, i);
            let b = root(&mut parent, j);
            parent[a] = b;
            // On a single axis adjacent sorted points suffice.
            if dims == 1 {
                break;
            }
        }
    }
    // Number by first occurrence in input order, just like sklearn.
    let mut components = vec![-1; n];
    let mut next = 0;
    for (i, label) in labels.iter_mut().enumerate() {
        let id = root(&mut parent, i);
        if components[id] == -1 {
            components[id] = next;
            next += 1;
        }
        *label = components[id];
    }
}

/// # Safety
/// data is a dense row-major n*dims matrix of doubles. labels is a disjoint
/// output array of n i32s. Both allocations remain live for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_cluster_v1(
    data: *const f64,
    n: usize,
    dims: usize,
    eps: f64,
    labels: *mut i32,
) -> i32 {
    if data.is_null()
        || labels.is_null()
        || !(1..=4096).contains(&n)
        || !(1..=2).contains(&dims)
        || !eps.is_finite()
        || eps <= 0.0
    {
        return -1;
    }
    let data = unsafe { std::slice::from_raw_parts(data, n * dims) };
    if !data.iter().all(|f| f.is_finite()) {
        return -1;
    }
    let labels = unsafe { std::slice::from_raw_parts_mut(labels, n) };
    cluster(data, dims, eps, labels);
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transitive_components_keep_input_order() {
        let mut labels = [-1; 6];
        cluster(&[7., 0., 5., 1., 6., 5.], 1, 1., &mut labels);
        assert_eq!(labels, [0, 1, 0, 1, 0, 0]);
        cluster(
            &[7., 0., 0., 0., 5., 0., 0., 1., 6., 0., 5., 0.],
            2,
            1.,
            &mut labels,
        );
        assert_eq!(labels, [0, 1, 0, 1, 0, 0]);
    }
    #[test]
    fn uses_manhattan_not_euclidean() {
        let mut labels = [-1; 3];
        cluster(&[1., 1., 4., 5., 4., 10.], 2, 5., &mut labels);
        assert_eq!(labels, [0, 1, 1]);
    }
}
